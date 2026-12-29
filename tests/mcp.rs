//! The MCP shim, driven the way an agent CLI drives it: `kevin mcp` as a
//! child process, JSON-RPC messages as lines on its stdin, replies read from
//! its stdout. Same shape as tools/hello_mcp.py.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::time::Duration;

use common::{Kevin, World, wait_until};
use kevin::ipc::Op;
use kevin::manager::status::State;
use serde_json::{Value, json};

const SOON: Duration = Duration::from_secs(10);

struct Client {
  child: Child,
  stdin: Option<ChildStdin>,
  stdout: BufReader<ChildStdout>,
  next_id: u64,
}

impl Client {
  fn start(world: &World, env: &[(&str, &str)]) -> Client {
    let mut command = world.command(&["mcp"]);
    command
      .envs(env.iter().copied())
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::inherit());
    let mut child = command.spawn().expect("start kevin mcp");
    let stdin = child.stdin.take();
    let stdout = BufReader::new(child.stdout.take().expect("stdout"));
    Client {
      child,
      stdin,
      stdout,
      next_id: 0,
    }
  }

  fn send(&mut self, message: &Value) {
    let stdin = self.stdin.as_mut().expect("stdin is open");
    writeln!(stdin, "{message}").expect("write to the shim");
    stdin.flush().expect("flush");
  }

  fn read(&mut self) -> Value {
    let mut line = String::new();
    self
      .stdout
      .read_line(&mut line)
      .expect("read from the shim");
    serde_json::from_str(&line)
      .unwrap_or_else(|e| panic!("the shim printed something that is not JSON ({e}): {line:?}"))
  }

  fn request(&mut self, method: &str, params: Value) -> Value {
    self.next_id += 1;
    let id = self.next_id;
    self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
    let reply = self.read();
    assert_eq!(reply["jsonrpc"], "2.0");
    assert_eq!(reply["id"], id, "{reply}");
    reply
  }

  /// The handshake every MCP client starts with.
  fn initialize(&mut self) -> Value {
    let reply = self.request(
      "initialize",
      json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
    );
    self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    reply
  }

  /// Calls a tool. Returns its text and whether it was an error.
  fn tool(&mut self, name: &str, arguments: Value) -> (String, bool) {
    let reply = self.request("tools/call", json!({"name": name, "arguments": arguments}));
    assert!(
      reply.get("error").is_none(),
      "tool failures are results, not protocol errors: {reply}"
    );
    let content = &reply["result"]["content"];
    assert_eq!(content.as_array().map(Vec::len), Some(1), "{reply}");
    assert_eq!(content[0]["type"], "text");
    let text = content[0]["text"].as_str().expect("text").to_string();
    (text, reply["result"]["isError"].as_bool().expect("isError"))
  }

  /// Closes stdin, as a client does when it is done, and waits for the shim to end.
  fn finish(mut self) -> i32 {
    drop(self.stdin.take());
    self
      .child
      .wait()
      .expect("wait for the shim")
      .code()
      .unwrap_or(-1)
  }
}

impl Drop for Client {
  fn drop(&mut self) {
    drop(self.stdin.take());
    let _ = self.child.kill();
    let _ = self.child.wait();
  }
}

/// M2 "done when": the scripted MCP test passes.
#[test]
fn the_whole_conversation() {
  let kevin = Kevin::start_with(&[("max_agents", "2"), ("mcp.result_max_bytes", "120")]);
  let today = kevin::paths::today();
  assert_eq!(kevin.call(Op::Ping)["shim_up"], false);

  let mut client = Client::start(&kevin, &[]);
  let hello = client.initialize();
  assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
  assert_eq!(hello["result"]["capabilities"], json!({"tools": {}}));
  assert_eq!(
    hello["result"]["serverInfo"],
    json!({"name": "kevin", "version": env!("CARGO_PKG_VERSION")})
  );
  // D9: the manager now knows a shim is there.
  wait_until("the manager to see the shim", SOON, || {
    kevin.call(Op::Ping)["shim_up"] == true
  });
  assert_eq!(client.request("ping", json!({}))["result"], json!({}));

  let tools = client.request("tools/list", json!({}));
  let names: Vec<&str> = tools["result"]["tools"]
    .as_array()
    .unwrap()
    .iter()
    .map(|t| t["name"].as_str().unwrap())
    .collect();
  assert_eq!(names, ["spawn_agent", "list_agents", "get_result"]);
  for tool in tools["result"]["tools"].as_array().unwrap() {
    assert!(tool["description"].as_str().unwrap().len() > 50);
    assert_eq!(tool["inputSchema"]["type"], "object");
  }

  let (text, is_error) = client.tool("list_agents", json!({}));
  assert_eq!((text.as_str(), is_error), ("No agents.", false));

  // spawn_agent returns at once with the spec's sentence.
  let (text, is_error) = client.tool(
    "spawn_agent",
    json!({"task": "script: work:0.3,ask:Which one?,work:0.3,finish\nTrace the UART timeout", "name": "uart-timeout", "claims": ["notes/uart.md"]}),
  );
  assert!(!is_error, "{text}");
  assert_eq!(
    text,
    format!(
      "Started agent uart-timeout. It will write its findings to findings/{today}-uart-timeout.md. You do not need to wait for it."
    )
  );

  // A second agent on the same note is started, with a warning.
  let (text, is_error) = client.tool(
    "spawn_agent",
    json!({"task": "script: work:60\nAlso the UART note", "claims": ["notes/uart.md"]}),
  );
  assert!(!is_error, "{text}");
  assert!(
    text.starts_with("Started agent also-the-uart-note."),
    "{text}"
  );
  assert!(
    text.contains("\nWarning: notes/uart.md is already claimed by the running agent uart-timeout."),
    "{text}"
  );

  // At capacity.
  let (text, is_error) = client.tool("spawn_agent", json!({"task": "one more"}));
  assert_eq!(
    (text.as_str(), is_error),
    (
      "Already running 2 agents (the limit). Ask the user before starting more.",
      true
    )
  );

  // Not finished: state and the last screen lines.
  kevin.wait_state("uart-timeout", State::NeedsInput, SOON);
  let (text, is_error) = client.tool("get_result", json!({"name": "uart-timeout"}));
  assert!(!is_error);
  assert!(
    text.starts_with("Agent uart-timeout has not finished. State: needs input."),
    "{text}"
  );
  assert!(text.contains("The last lines of its screen:"), "{text}");
  assert!(
    text.contains("Which one?") && text.contains("? waiting for input"),
    "{text}"
  );

  let (text, _) = client.tool("list_agents", json!({}));
  let lines: Vec<&str> = text.lines().collect();
  assert_eq!(lines.len(), 2, "{text}");
  assert!(
    lines[0].starts_with("uart-timeout  needs input  running "),
    "{text}"
  );
  assert!(lines[0].contains(&format!("findings/{today}-uart-timeout.md  script: work:0.3,ask:Which one?,work:0.3,finish Trace the UART timeout")), "{text}");
  assert!(
    lines[1].starts_with("also-the-uart-note  working  "),
    "{text}"
  );

  // There is no MCP tool for answering an agent. The user does that.
  kevin.ok(&["send", "uart-timeout", "the first\\r"]);
  kevin.wait_state("uart-timeout", State::Closed, SOON);

  // Finished: the findings file, cut at result_max_bytes with a note.
  let (text, is_error) = client.tool("get_result", json!({"name": "uart-timeout"}));
  assert!(!is_error);
  assert!(
    text.starts_with("Fake agent uart-timeout finished its script."),
    "{text}"
  );
  assert!(
    text.ends_with(&format!(
      "\n\n[Cut at 120 bytes. The full findings file is findings/{today}-uart-timeout.md.]"
    )),
    "{text}"
  );

  // Unknown agent, with the names that do exist.
  let (text, is_error) = client.tool("get_result", json!({"name": "nobody"}));
  assert_eq!(
    (text.as_str(), is_error),
    (
      "No agent named nobody. Known agents: uart-timeout, also-the-uart-note.",
      true
    )
  );

  // A findings file from an earlier day is found by name.
  std::fs::write(
    kevin.vault.join("findings/2026-11-30-old-work.md"),
    "Old answer.\n",
  )
  .unwrap();
  let (text, is_error) = client.tool("get_result", json!({"name": "old-work"}));
  assert_eq!((text.as_str(), is_error), ("Old answer.\n", false));

  // Nine tool calls went through the shim. The handshake does not count.
  assert_eq!(kevin.call(Op::Ping)["shim_calls"], 9);
  assert_eq!(client.finish(), 0);
  wait_until("the manager to see the shim go", SOON, || {
    kevin.call(Op::Ping)["shim_up"] == false
  });
}

#[test]
fn without_a_manager_every_tool_says_how_to_start_one() {
  let world = World::new(&[]);
  let mut client = Client::start(&world, &[]);
  client.initialize();
  assert_eq!(
    client.request("tools/list", json!({}))["result"]["tools"]
      .as_array()
      .unwrap()
      .len(),
    3
  );
  for (name, arguments) in [
    ("spawn_agent", json!({"task": "x"})),
    ("list_agents", json!({})),
    ("get_result", json!({"name": "x"})),
  ] {
    let (text, is_error) = client.tool(name, arguments);
    assert!(is_error, "{name}");
    assert_eq!(
      text,
      "kevin is not running. Ask the user to start it by running \"kevin\" in a terminal pane, then try again."
    );
  }
  assert_eq!(client.finish(), 0);
}

/// The recursion guard: a shim that runs inside an agent offers no tools.
#[test]
fn inside_an_agent_the_shim_offers_no_tools() {
  let kevin = Kevin::start();
  let mut client = Client::start(&kevin, &[("KEVIN_AGENT", "uart-timeout")]);
  client.initialize();
  assert_eq!(
    client.request("tools/list", json!({}))["result"]["tools"],
    json!([])
  );
  let (text, is_error) = client.tool("spawn_agent", json!({"task": "more agents"}));
  assert!(is_error);
  assert!(
    text.contains("Background agents cannot start or inspect other agents."),
    "{text}"
  );
  let (_, is_error) = client.tool("list_agents", json!({}));
  assert!(is_error);
  assert_eq!(kevin.agents().len(), 0);
  // And it does not announce itself as the main session's shim.
  assert_eq!(kevin.call(Op::Ping)["shim_up"], false);
  assert_eq!(client.finish(), 0);
}

#[test]
fn protocol_details() {
  let world = World::new(&[]);
  let mut client = Client::start(&world, &[]);
  // Garbage gets a parse error and the shim carries on.
  let stdin = client.stdin.as_mut().unwrap();
  writeln!(stdin, "this is not json").unwrap();
  let reply = client.read();
  assert_eq!(reply["error"]["code"], -32700);
  assert_eq!(reply["id"], Value::Null);
  // Blank lines and notifications get no answer at all, so the next reply is the ping's.
  let stdin = client.stdin.as_mut().unwrap();
  writeln!(stdin).unwrap();
  client.send(
    &json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 7}}),
  );
  assert_eq!(client.request("ping", json!({}))["result"], json!({}));
  assert_eq!(
    client.request("resources/list", json!({}))["error"]["code"],
    -32601
  );
  // String ids come back as strings.
  client.send(&json!({"jsonrpc": "2.0", "id": "abc", "method": "tools/list"}));
  assert_eq!(client.read()["id"], "abc");
  // A client that names no protocol version gets the baseline one.
  client.send(&json!({"jsonrpc": "2.0", "id": 99, "method": "initialize"}));
  assert_eq!(client.read()["result"]["protocolVersion"], "2024-11-05");
  assert_eq!(client.finish(), 0);
}

#[test]
fn a_broken_config_reaches_the_main_session_as_a_tool_result() {
  let world = World::new(&[("agnet_cmd", "\"typo\"")]);
  let mut client = Client::start(&world, &[]);
  client.initialize();
  let (text, is_error) = client.tool("list_agents", json!({}));
  assert!(is_error);
  assert!(
    text.starts_with("kevin cannot read its config file:") && text.contains("agnet_cmd"),
    "{text}"
  );
}

/// M2 "done when": `kevin doctor` passes.
#[test]
fn doctor_passes_and_fails_for_the_right_reasons() {
  let world = World::new(&[]);
  let report = world.ok(&["doctor"]);
  for line in [
    "ok    config: read from",
    "ok    launch_dir:",
    "ok    agent_cmd:",
    "ok    findings_dir:",
    "ok    terminal: a program started on a pseudo-terminal and its output was read",
    "ok    process table: a tagged test process was found",
    "note  manager: not running.",
    "ok    waiting_patterns: 1 pattern(s)",
    "All checks passed.",
  ] {
    assert!(report.contains(line), "missing {line:?} in:\n{report}");
  }
  assert!(!report.contains("FAIL"), "{report}");
  assert!(
    !world.home.exists() && !world.vault.join("findings").exists(),
    "doctor changes nothing"
  );

  // With a manager running it says so.
  let kevin = Kevin::start();
  let report = kevin.ok(&["doctor"]);
  assert!(
    report.contains(&format!(
      "ok    manager: running, pid {}, 0 agent(s)",
      kevin.pid
    )),
    "{report}"
  );

  // What the work machine looks like before anything is configured.
  let bare = World::new(&[
    ("agent_cmd", "\"devin-fed\""),
    ("status.waiting_patterns", "[]"),
    ("launch_dir", "\"/no/such/vault\""),
  ]);
  let out = bare.run(&["doctor"]);
  assert_eq!(out.status.code(), Some(1));
  let report = String::from_utf8_lossy(&out.stdout);
  assert!(
    report.contains("FAIL  agent_cmd: agent_cmd \"devin-fed\" was not found on PATH"),
    "{report}"
  );
  assert!(
    report.contains("FAIL  launch_dir: /no/such/vault is not a directory"),
    "{report}"
  );
  assert!(
    report.contains("note  waiting_patterns: none set."),
    "{report}"
  );
  assert!(report.contains("checks failed."), "{report}");

  let broken = World::new(&[("agnet_cmd", "\"typo\"")]);
  let out = broken.run(&["doctor"]);
  assert_eq!(out.status.code(), Some(1));
  assert!(String::from_utf8_lossy(&out.stdout).contains("FAIL  config:"));
}
