//! A manager under test: a vault, a private kevin home, a config with short
//! timings, and a headless manager running in them.

use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use kevin::ipc::client;
use kevin::ipc::{AgentInfo, Op};
use kevin::manager::procs::Procs;
use kevin::manager::status::State;
use rustix::process::Signal;
use serde_json::Value;

use super::{TestDir, fake_agent_bin, guarded_command, kevin_bin, wait_until};

/// The settings every test manager starts from: timings short enough that a
/// lifecycle test takes seconds.
const TEST_CONFIG: &[(&str, &str)] = &[
  ("findings_dir", "\"findings\""),
  ("max_agents", "8"),
  ("status.tick_secs", "0.05"),
  ("status.quiet_after_secs", "1.5"),
  ("status.waiting_after_secs", "0.3"),
  ("status.waiting_patterns", "['\\? waiting for input']"),
  ("status.done_grace_secs", "0.3"),
  // Most tests want an agent gone as soon as it has its findings.
  ("close.auto_close", "true"),
  ("close.exit_timeout_secs", "1.0"),
  ("close.term_timeout_secs", "1.0"),
];

/// A place for a manager to run in.
pub struct World {
  pub dir: TestDir,
  pub vault: PathBuf,
  pub home: PathBuf,
  pub socket: PathBuf,
  pub config: PathBuf,
}

impl World {
  /// `overrides` are dotted config keys with TOML values, such as
  /// `("close.auto_close", "false")`.
  pub fn new(overrides: &[(&str, &str)]) -> World {
    let dir = TestDir::new();
    let vault = dir.join("vault");
    std::fs::create_dir_all(&vault).expect("vault");
    let agent = format!("{:?}", fake_agent_bin().to_string_lossy());
    let launch = format!("{:?}", vault.to_string_lossy());
    let mut settings: Vec<(String, String)> = vec![
      ("agent_cmd".to_string(), agent),
      ("launch_dir".to_string(), launch),
    ];
    for (key, value) in TEST_CONFIG.iter().chain(overrides) {
      settings.retain(|(k, _)| k != key);
      settings.push((key.to_string(), value.to_string()));
    }
    let text: String = settings
      .iter()
      .map(|(k, v)| format!("{k} = {v}\n"))
      .collect();
    let config = dir.join("kevin.toml");
    std::fs::write(&config, text).expect("config");
    World {
      home: dir.join("home"),
      socket: dir.join("k.sock"),
      vault,
      config,
      dir,
    }
  }

  /// The arguments that make a kevin command use this world's config.
  pub fn args<'a>(&'a self, args: &[&'a str]) -> Vec<&'a str> {
    let mut all = vec!["--config", self.config.to_str().expect("config path")];
    all.extend_from_slice(args);
    all
  }

  /// The environment that puts a program into this world.
  pub fn env(&self) -> Vec<(&'static str, String)> {
    vec![
      ("KEVIN_HOME", self.home.to_string_lossy().into_owned()),
      ("KEVIN_SOCKET", self.socket.to_string_lossy().into_owned()),
    ]
  }

  /// A kevin command in this world, with the network forbidden.
  pub fn command(&self, args: &[&str]) -> Command {
    let mut cmd = guarded_command(&kevin_bin(), &self.args(args), self.dir.path());
    cmd
      .current_dir(&self.vault)
      .envs(self.env())
      .env_remove("KEVIN_AGENT");
    cmd
  }

  /// Runs a kevin client command to its end.
  pub fn run(&self, args: &[&str]) -> Output {
    self
      .command(args)
      .stdin(Stdio::null())
      .output()
      .expect("run kevin")
  }

  /// Runs a kevin client command that must succeed, and returns what it printed.
  pub fn ok(&self, args: &[&str]) -> String {
    let out = self.run(args);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
      out.status.success(),
      "kevin {args:?} failed: {stdout}{stderr}"
    );
    stdout.into_owned()
  }

  /// Runs a kevin client command that must fail, and returns its error text.
  pub fn fails(&self, args: &[&str]) -> String {
    let out = self.run(args);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
      !out.status.success(),
      "kevin {args:?} should have failed: {stdout}"
    );
    String::from_utf8_lossy(&out.stderr).into_owned()
  }

  pub fn call(&self, op: Op) -> Value {
    client::call(&self.socket, op, None).expect("the manager answers")
  }

  pub fn log(&self) -> String {
    std::fs::read_to_string(self.home.join("kevin.log")).unwrap_or_default()
  }

  /// The state changes of one agent, as the manager logged them.
  pub fn transitions(&self, name: &str) -> Vec<String> {
    let mark = format!("agent {name}: ");
    let log = self.log();
    let changes = log
      .lines()
      .filter_map(|line| line.split_once(&mark))
      .map(|(_, rest)| rest);
    changes
      .filter(|rest| rest.contains(" -> "))
      .map(str::to_string)
      .collect()
  }

  pub fn up(&self) -> bool {
    client::call(&self.socket, Op::Ping, None).is_ok()
  }

  pub fn manager_pid(&self) -> u32 {
    self.call(Op::Ping)["pid"]
      .as_u64()
      .expect("pid in the ping reply") as u32
  }

  pub fn agents(&self) -> Vec<AgentInfo> {
    serde_json::from_value(self.call(Op::List)["agents"].clone()).expect("agents")
  }

  pub fn agent(&self, name: &str) -> AgentInfo {
    let found = self.agents().into_iter().find(|a| a.name == name);
    found.unwrap_or_else(|| panic!("no agent {name}"))
  }

  pub fn screen_of(&self, name: &str) -> String {
    let reply = self.call(Op::Dump {
      name: name.to_string(),
    });
    let lines = reply["lines"]
      .as_array()
      .into_iter()
      .flatten()
      .filter_map(Value::as_str);
    lines.collect::<Vec<_>>().join("\n")
  }

  /// The figures the manager keeps about an agent: output rate, CPU, memory.
  pub fn telemetry_of(&self, name: &str) -> Value {
    let reply = self.call(Op::Dump {
      name: name.to_string(),
    });
    reply["telemetry"].clone()
  }

  /// Waits until the agent is in the given state. Panics with its Screen on timeout.
  pub fn wait_state(&self, name: &str, state: State, timeout: Duration) {
    let end = Instant::now() + timeout;
    loop {
      let now = self.agent(name);
      if now.state == state {
        return;
      }
      if Instant::now() >= end {
        panic!(
          "agent {name} is {:?} ({:?}), not {state:?}, after {timeout:?}\n--- screen ---\n{}\n--------------",
          now.state,
          now.note,
          self.screen_of(name)
        );
      }
      std::thread::sleep(Duration::from_millis(20));
    }
  }

  pub fn wait_screen(&self, name: &str, text: &str, timeout: Duration) {
    let what = format!("{text:?} on the screen of {name}");
    wait_until(&what, timeout, || self.screen_of(name).contains(text));
  }

  /// Every process that carries a tag of the manager with this process id.
  pub fn tagged(&self, manager_pid: u32) -> Vec<u32> {
    let prefix = format!("{manager_pid}-");
    let mut procs = Procs::new().expect("process table");
    let tags = procs
      .tags()
      .into_iter()
      .filter(|(tag, _)| tag.starts_with(&prefix));
    let mut found: Vec<u32> = tags.flat_map(|(_, pids)| pids).collect();
    found.sort_unstable();
    found
  }

  /// Fails unless every process an agent of that manager started is gone.
  pub fn assert_nothing_left(&self, manager_pid: u32, within: Duration) {
    let end = Instant::now() + within;
    loop {
      let left = self.tagged(manager_pid);
      if left.is_empty() {
        return;
      }
      if Instant::now() >= end {
        panic!("processes left behind: {left:?}");
      }
      std::thread::sleep(Duration::from_millis(50));
    }
  }
}

/// A headless manager running in a [`World`]. Stopped when dropped.
pub struct Kevin {
  pub world: World,
  pub pid: u32,
  child: Child,
}

impl std::ops::Deref for Kevin {
  type Target = World;
  fn deref(&self) -> &World {
    &self.world
  }
}

impl Kevin {
  pub fn start() -> Kevin {
    Kevin::start_with(&[])
  }

  pub fn start_with(overrides: &[(&str, &str)]) -> Kevin {
    Kevin::start_in(World::new(overrides))
  }

  pub fn start_in(world: World) -> Kevin {
    let mut command = world.command(&["--headless"]);
    command
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::inherit());
    let child = command.spawn().expect("start the manager");
    let mut kevin = Kevin {
      world,
      pid: 0,
      child,
    };
    wait_until("the manager to answer", Duration::from_secs(10), || {
      kevin.world.up()
    });
    kevin.pid = kevin.world.manager_pid();
    assert_eq!(
      kevin.pid,
      kevin.child.id(),
      "the manager is the process the test started"
    );
    kevin
  }

  /// Starts a fake agent with a script. Returns what `kevin spawn` printed.
  pub fn spawn_agent(&self, name: &str, script: &str) -> String {
    let task = format!("script: {script}\nTest task for {name}");
    self.world.ok(&["spawn", "--name", name, &task])
  }

  pub fn signal(&self, signal: Signal) {
    kevin::manager::pty::signal_pid(self.pid, signal);
  }

  /// Waits for the manager to end.
  pub fn wait_exit(&mut self, timeout: Duration) -> ExitStatus {
    let end = Instant::now() + timeout;
    loop {
      if let Some(status) = self.child.try_wait().expect("wait for the manager") {
        return status;
      }
      assert!(
        Instant::now() < end,
        "the manager is still running after {timeout:?}"
      );
      std::thread::sleep(Duration::from_millis(20));
    }
  }
}

impl Drop for Kevin {
  fn drop(&mut self) {
    if let Ok(None) = self.child.try_wait() {
      // Ask first, so the manager takes its agents with it.
      self.signal(Signal::TERM);
      let end = Instant::now() + Duration::from_secs(8);
      while Instant::now() < end && matches!(self.child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(20));
      }
      let _ = self.child.kill();
      let _ = self.child.wait();
    }
    if std::thread::panicking() {
      eprintln!("--- manager log ---\n{}-------------------", self.log());
    }
  }
}
