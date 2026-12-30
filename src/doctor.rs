//! `kevin doctor`: checks that this machine can run kevin, and says what to
//! fix when it cannot. It changes nothing and needs no running manager.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::config::{Loaded, Truecolor};
use crate::ipc::Op;
use crate::ipc::client::{self, CallError};
use crate::manager::procs::{Procs, TAG_VAR};
use crate::manager::pty::{Pty, Spawn};
use crate::paths;
use crate::tui::theme;

/// The hidden step the process-table check starts: a kevin that only sleeps.
pub const NAP_STEP: &str = "__nap";

#[derive(Default)]
struct Report {
  failures: usize,
}

impl Report {
  fn ok(&mut self, what: &str, detail: impl std::fmt::Display) {
    println!("ok    {what}: {detail}");
  }

  fn note(&mut self, what: &str, detail: impl std::fmt::Display) {
    println!("note  {what}: {detail}");
  }

  fn fail(&mut self, what: &str, detail: impl std::fmt::Display) {
    self.failures += 1;
    println!("FAIL  {what}: {detail}");
  }
}

/// Tries to create and remove a file in the directory.
fn writable(dir: &Path) -> Result<(), String> {
  let probe = dir.join(format!(".kevin-doctor-{}", std::process::id()));
  std::fs::File::create(&probe).map_err(|e| e.to_string())?;
  std::fs::remove_file(&probe).map_err(|e| e.to_string())
}

/// Checks a directory kevin will write to. One that does not exist yet is
/// fine when the nearest directory above it is writable.
fn check_dir(report: &mut Report, what: &str, dir: &Path) {
  let shown = paths::display_tilde(dir);
  if dir.is_dir() {
    match writable(dir) {
      Ok(()) => report.ok(what, format!("{shown} is writable")),
      Err(e) => report.fail(what, format!("{shown} is not writable: {e}")),
    }
    return;
  }
  if dir.exists() {
    report.fail(what, format!("{shown} exists but is not a directory"));
    return;
  }
  match dir.ancestors().find(|a| a.is_dir()) {
    Some(above) if writable(above).is_ok() => report.ok(
      what,
      format!("{shown} does not exist yet. kevin creates it when it starts"),
    ),
    Some(above) => report.fail(
      what,
      format!(
        "{shown} does not exist, and {} is not writable",
        paths::display_tilde(above)
      ),
    ),
    None => report.fail(what, format!("{shown} does not exist")),
  }
}

/// Starts a program on a terminal of kevin's own and reads what it prints.
/// This is the mechanism every agent runs on.
fn check_terminal(report: &mut Report, me: &Path) {
  let spawned = Pty::spawn(&Spawn {
    helper: me,
    program: me.as_os_str(),
    args: &["--version".into()],
    cwd: Path::new("/"),
    env: &[],
    rows: 24,
    cols: 80,
  });
  let mut pty = match spawned {
    Ok(pty) => pty,
    Err(e) => return report.fail("terminal", format!("cannot open a pseudo-terminal: {e}")),
  };
  let (tx, rx) = std::sync::mpsc::channel();
  if let Ok(mut reader) = pty.reader() {
    std::thread::spawn(move || {
      let mut all = Vec::new();
      let mut buf = [0u8; 1024];
      while let Ok(n) = reader.read(&mut buf) {
        if n == 0 {
          break;
        }
        all.extend_from_slice(&buf[..n]);
        if all.contains(&b'\n') {
          break;
        }
      }
      let _ = tx.send(String::from_utf8_lossy(&all).into_owned());
    });
  }
  let printed = rx.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
  let end = Instant::now() + Duration::from_secs(5);
  while pty.alive() && Instant::now() < end {
    pty.try_wait();
    std::thread::sleep(Duration::from_millis(10));
  }
  if printed.contains(concat!("kevin ", env!("CARGO_PKG_VERSION"))) {
    report.ok(
      "terminal",
      "a program started on a pseudo-terminal and its output was read",
    );
  } else {
    report.fail(
      "terminal",
      format!("a program started on a pseudo-terminal printed {printed:?}, not the expected line"),
    );
  }
}

/// Starts a tagged process and looks for it in the process table. Closing
/// agents without leaving anything behind depends on this.
fn check_process_table(report: &mut Report, me: &Path) {
  let Some(mut procs) = Procs::new() else {
    return report.fail(
      "process table",
      "cannot be read on this machine. Leftover processes of agents could not be found",
    );
  };
  let tag = format!("doctor-{}", std::process::id());
  let child = Command::new(me)
    .arg(NAP_STEP)
    .arg("20")
    .env(TAG_VAR, &tag)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .spawn();
  let mut child = match child {
    Ok(child) => child,
    Err(e) => return report.fail("process table", format!("cannot start a test process: {e}")),
  };
  let end = Instant::now() + Duration::from_secs(3);
  let mut found = false;
  while !found && Instant::now() < end {
    found = procs.tagged(&tag).contains(&child.id());
    if !found {
      std::thread::sleep(Duration::from_millis(50));
    }
  }
  let _ = child.kill();
  let _ = child.wait();
  if found {
    report.ok(
      "process table",
      "a tagged test process was found, so leftovers of agents can be stopped",
    );
  } else {
    report.fail("process table", "a tagged test process was not found. A process an agent moves out of its group could be left running");
  }
}

fn check_manager(report: &mut Report, socket: &Path) {
  let shown = paths::display_tilde(socket);
  match client::call(socket, Op::Ping, None) {
    Ok(reply) => report.ok(
      "manager",
      format!(
        "running, pid {}, {} agent(s), socket {shown}",
        reply["pid"].as_u64().unwrap_or(0),
        reply["agents"].as_u64().unwrap_or(0)
      ),
    ),
    Err(CallError::NotRunning) => {
      if socket.exists() {
        report.note(
          "manager",
          format!(
            "not running. The socket file {shown} is left over and is replaced at the next start"
          ),
        );
      } else {
        report.note(
          "manager",
          format!("not running. Start it with \"kevin\" in a terminal pane. Socket: {shown}"),
        );
      }
      match socket.parent() {
        Some(dir) => check_dir(report, "socket directory", dir),
        None => report.fail("socket directory", format!("{shown} has no directory")),
      }
    }
    Err(e) => report.fail("manager", e),
  }
}

/// Says whether the theme's colours reach the terminal as they are.
fn check_colours(report: &mut Report, setting: Truecolor) {
  let var = |name: &str| std::env::var(name).ok();
  let (yes, why) = theme::truecolor(setting, var);
  if yes {
    report.ok("colours", format!("24-bit, because {why}"));
  } else {
    report.note(
      "colours",
      format!(
        "the 256 standard colours, because {why}. They have no blue-grey, so the background \
         shows as plain grey. If this terminal can show 24-bit colour, set truecolor = \
         \"always\" under [ui]"
      ),
    );
  }
  if yes && var("TMUX").is_some_and(|value| !value.is_empty()) {
    report.note(
      "colours",
      "inside tmux. If the background still shows as plain grey, tmux has not been told that \
       the terminal around it takes 24-bit colour. In ~/.tmux.conf: \
       set -as terminal-features \",xterm-256color:RGB\"",
    );
  }
}

/// Runs every check, prints one line each, and returns the exit code.
pub fn run(explicit: Option<&Path>) -> i32 {
  let mut report = Report::default();
  println!("kevin {} doctor", env!("CARGO_PKG_VERSION"));
  let loaded = match Loaded::load(explicit) {
    Ok(loaded) => loaded,
    Err(e) => {
      report.fail("config", e);
      println!("1 check failed. The other checks need a readable config.");
      return 1;
    }
  };
  match &loaded.source {
    Some(path) => report.ok(
      "config",
      format!("read from {}", paths::display_tilde(path)),
    ),
    None => report.ok(
      "config",
      "no config file found, using the built-in defaults",
    ),
  }

  let launch = &loaded.launch_dir;
  if launch.is_dir() {
    report.ok(
      "launch_dir",
      format!("{} (agents start here)", paths::display_tilde(launch)),
    );
  } else {
    report.fail(
      "launch_dir",
      format!("{} is not a directory", paths::display_tilde(launch)),
    );
  }

  let me: PathBuf = match std::env::current_exe() {
    Ok(me) => me,
    Err(e) => {
      report.fail("kevin", format!("cannot find its own program file: {e}"));
      return 1;
    }
  };
  match crate::manager::resolve_agent_cmd(&loaded, &me) {
    Ok(path) => report.ok(
      "agent_cmd",
      format!(
        "{} is {}",
        loaded.config.agent_cmd,
        paths::display_tilde(&path)
      ),
    ),
    Err(e) => report.fail("agent_cmd", e),
  }

  check_dir(&mut report, "findings_dir", &loaded.findings_dir());
  check_dir(&mut report, "kevin's own directory", &paths::kevin_home());
  check_terminal(&mut report, &me);
  check_process_table(&mut report, &me);
  check_manager(&mut report, &loaded.socket_path());

  check_colours(&mut report, loaded.config.ui.truecolor);

  let export = &loaded.config.usage.export_args;
  if export.is_empty() {
    report.note(
      "token counts",
      "off. They come from an export file the agent CLI writes. If it can write one, \
       name the arguments in export_args under [usage]",
    );
  } else {
    report.ok(
      "token counts",
      format!(
        "on. Agents are started with \"{}\", and the files go to {}. Totals are kept in {}",
        export.join(" "),
        paths::display_tilde(&paths::usage_dir()),
        paths::display_tilde(&paths::spent_file())
      ),
    );
  }

  if loaded.config.status.waiting_patterns.is_empty() {
    report.note(
      "waiting_patterns",
      "none set. Agents that wait for you will show as quiet, not as needs input",
    );
  } else {
    report.ok(
      "waiting_patterns",
      format!("{} pattern(s)", loaded.config.status.waiting_patterns.len()),
    );
  }

  match report.failures {
    0 => println!("All checks passed."),
    1 => println!("1 check failed."),
    n => println!("{n} checks failed."),
  }
  i32::from(report.failures > 0)
}
