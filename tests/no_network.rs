//! Kevin makes no network connections (docs/PLAN.md section 11).
//!
//! This file inspects the built binaries. The other tests run every process
//! inside a guard that forbids the network (see `common::guarded`).

mod common;

use std::path::Path;
use std::process::Command;

/// Functions that turn a host name into an address. A binary that cannot
/// call any of them has no way to reach a named endpoint.
const NAME_LOOKUP: &[&str] = &[
  "getaddrinfo",
  "gethostbyname",
  "gethostbyname2",
  "gethostbyaddr",
  "getnameinfo",
  "res_init",
  "res_query",
  "res_search",
];

/// Functions for sending and receiving datagrams. Checked on macOS, where
/// the list of what a Unix socket needs is known not to include them.
const DATAGRAM: &[&str] = &["sendto", "sendmsg", "recvfrom", "recvmsg"];

/// The system functions a binary can call, by name.
fn imported_functions(binary: &Path) -> Vec<String> {
  let mut nm = Command::new("nm");
  if cfg!(target_os = "macos") {
    nm.arg("-u");
  } else {
    nm.args(["-D", "--undefined-only"]);
  }
  let output = nm
    .arg(binary)
    .output()
    .expect("`nm` is needed for this test. It comes with the C toolchain (binutils on Linux, the command line tools on macOS)");
  assert!(
    output.status.success(),
    "nm failed: {}",
    String::from_utf8_lossy(&output.stderr)
  );
  String::from_utf8_lossy(&output.stdout)
    .lines()
    .filter_map(|line| line.split_whitespace().last())
    .map(|name| {
      name
        .split('@')
        .next()
        .unwrap_or(name)
        .trim_start_matches('_')
        .to_string()
    })
    .collect()
}

#[test]
fn the_binaries_cannot_look_up_a_host_name() {
  for binary in [common::kevin_bin(), common::fake_agent_bin()] {
    let imports = imported_functions(&binary);
    assert!(
      imports.len() > 20,
      "nm listed too little for {}: {imports:?}",
      binary.display()
    );
    let mut forbidden: Vec<&str> = NAME_LOOKUP.to_vec();
    if cfg!(target_os = "macos") {
      forbidden.extend_from_slice(DATAGRAM);
    }
    let found: Vec<&String> = imports
      .iter()
      .filter(|name| forbidden.contains(&name.as_str()))
      .collect();
    assert!(
      found.is_empty(),
      "{} can call network functions it must not have: {found:?}",
      binary.display()
    );
  }
}

/// Reads the output of `strace -f -e trace=network` and returns every line
/// that is about a socket other than a Unix domain socket.
fn network_use(trace: &str) -> Vec<String> {
  let mut bad = Vec::new();
  for line in trace.lines() {
    // Lines about a process ending or a signal are not system calls.
    if line.contains("+++") || line.contains("---") {
      continue;
    }
    let makes_socket = line.contains("socket(") || line.contains("socketpair(");
    let names_family = line.contains("sa_family=");
    if (makes_socket || names_family) && !line.contains("AF_UNIX") && !line.contains("AF_LOCAL") {
      bad.push(line.to_string());
    }
    // Sending to an address needs no connect first.
    if (line.contains("sendto(") || line.contains("sendmsg(")) && line.contains("AF_INET") {
      bad.push(line.to_string());
    }
  }
  bad
}

#[test]
fn the_trace_reader_tells_unix_sockets_from_the_network() {
  let clean = "\
4321 socket(AF_UNIX, SOCK_STREAM|SOCK_CLOEXEC, 0) = 3
4321 bind(3, {sa_family=AF_UNIX, sun_path=\"/tmp/kv1/k.sock\"}, 18) = 0
4321 listen(3, 4096)                   = 0
4321 accept4(3, {sa_family=AF_UNIX}, [110 => 2], SOCK_CLOEXEC) = 5
4400 connect(3, {sa_family=AF_UNIX, sun_path=\"/tmp/kv1/k.sock\"}, 18) = 0
4321 recvfrom(5, \"{\\\"op\\\":\\\"ping\\\"}\\n\", 8192, 0, NULL, NULL) = 14
4400 +++ exited with 0 +++
4321 --- SIGCHLD {si_signo=SIGCHLD, si_code=CLD_EXITED, si_pid=4400} ---
";
  assert_eq!(network_use(clean), Vec::<String>::new());
  for line in [
    "77 socket(AF_INET, SOCK_STREAM|SOCK_CLOEXEC, IPPROTO_TCP) = 3",
    "77 socket(AF_INET6, SOCK_DGRAM, IPPROTO_IP) = 4",
    "77 connect(3, {sa_family=AF_INET, sin_port=htons(443), sin_addr=inet_addr(\"93.184.216.34\")}, 16) = 0",
    "77 socket(AF_NETLINK, SOCK_RAW|SOCK_CLOEXEC, NETLINK_ROUTE) = 3",
    "77 sendto(4, \"x\", 1, 0, {sa_family=AF_INET, sin_port=htons(53)}, 16) = 1",
  ] {
    assert!(!network_use(line).is_empty(), "{line}");
  }
}

/// Linux: runs a manager, an agent, the client commands and the MCP shim
/// under `strace` and fails on any socket that is not a Unix domain socket.
/// On macOS every test process already runs inside a sandbox that kills it
/// on a network attempt, so there is nothing more to do here.
#[test]
fn nothing_touches_the_network_while_kevin_runs() {
  if !cfg!(target_os = "linux") {
    return;
  }
  if std::env::var_os("KEVIN_NO_STRACE").is_some() {
    eprintln!("KEVIN_NO_STRACE is set: the network trace was skipped");
    return;
  }
  let found = Command::new("strace")
    .arg("-V")
    .output()
    .is_ok_and(|out| out.status.success());
  assert!(
    found,
    "this test needs strace (sudo apt install strace). Set KEVIN_NO_STRACE=1 to skip it, \
     which leaves the no-network rule unchecked on this machine"
  );

  use std::io::Write;
  use std::process::Stdio;
  use std::time::Duration;

  let world = common::World::new(&[]);
  let traced = |trace: &Path, args: &[&str]| {
    let mut command = Command::new("strace");
    command
      .args(["-f", "-e", "trace=network", "-o"])
      .arg(trace)
      .arg(common::kevin_bin());
    command
      .args(world.args(args))
      .envs(world.env())
      .env_remove("KEVIN_AGENT")
      .current_dir(&world.vault);
    command
  };

  // The manager, and through it the fake agent.
  let manager_trace = world.dir.join("manager.strace");
  let mut manager = traced(&manager_trace, &["--headless"])
    .stdin(Stdio::null())
    .spawn()
    .expect("start strace");
  common::wait_until("the manager to answer", Duration::from_secs(20), || {
    world.up()
  });
  let manager_pid = world.manager_pid();

  // The client commands.
  let client_trace = world.dir.join("client.strace");
  let run = |args: &[&str]| {
    let out = traced(&client_trace, args)
      .stdin(Stdio::null())
      .output()
      .expect("run kevin under strace");
    assert!(
      out.status.success(),
      "kevin {args:?}: {}",
      String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read_to_string(&client_trace).unwrap_or_default()
  };
  let mut traces = vec![run(&[
    "spawn",
    "--name",
    "traced",
    "Look around. script: work:0.3,ask:Which one?,finish",
  ])];
  world.wait_state(
    "traced",
    kevin::manager::status::State::NeedsInput,
    Duration::from_secs(20),
  );
  traces.push(run(&["list"]));
  traces.push(run(&["send", "traced", "this one\\r"]));
  world.wait_state(
    "traced",
    kevin::manager::status::State::Closed,
    Duration::from_secs(20),
  );
  traces.push(run(&["result", "traced"]));
  traces.push(run(&["doctor"]));

  // The MCP shim.
  let shim_trace = world.dir.join("shim.strace");
  let mut shim = traced(&shim_trace, &["mcp"])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .spawn()
    .expect("start the shim");
  let mut stdin = shim.stdin.take().expect("stdin");
  for message in [
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
    r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_agents","arguments":{}}}"#,
    r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_result","arguments":{"name":"traced"}}}"#,
  ] {
    writeln!(stdin, "{message}").expect("write to the shim");
  }
  drop(stdin);
  let shim_out = shim.wait_with_output().expect("the shim ends");
  assert!(
    String::from_utf8_lossy(&shim_out.stdout).contains("Fake agent traced finished its script.")
  );
  traces.push(std::fs::read_to_string(&shim_trace).unwrap_or_default());

  // Stop the manager and read its trace, which includes the agent's.
  kevin::manager::pty::signal_pid(manager_pid, rustix::process::Signal::TERM);
  let _ = manager.wait();
  let manager_text = std::fs::read_to_string(&manager_trace).unwrap_or_default();
  assert!(
    manager_text.contains("AF_UNIX"),
    "the manager's trace shows no Unix socket, so the trace itself did not work:\n{manager_text}"
  );
  traces.push(manager_text);

  let bad: Vec<String> = traces.iter().flat_map(|t| network_use(t)).collect();
  assert!(
    bad.is_empty(),
    "kevin used the network:\n{}",
    bad.join("\n")
  );
}
