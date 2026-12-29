//! Shared helpers for the integration tests.
//!
//! Every kevin or fake-agent process a test starts goes through [`guarded`],
//! which forbids the network (docs/PLAN.md section 11). On macOS a network
//! attempt kills the process, so the test fails.
#![allow(dead_code)]

mod world;
// Not every test file uses both.
#[allow(unused_imports)]
pub use world::{Kevin, World};

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use kevin::manager::pty::{Pty, Spawn};
use kevin::manager::screen::Screen;

pub fn kevin_bin() -> PathBuf {
  PathBuf::from(env!("CARGO_BIN_EXE_kevin"))
}

pub fn fake_agent_bin() -> PathBuf {
  PathBuf::from(env!("CARGO_BIN_EXE_fake-agent"))
}

/// A directory for one test, removed when the test ends. The path is kept
/// short because a Unix socket path has a small length limit.
pub struct TestDir {
  path: PathBuf,
}

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

impl TestDir {
  pub fn new() -> TestDir {
    let base = std::env::temp_dir().canonicalize().expect("temp dir");
    let n = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
    let path = base.join(format!("kv{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("create test dir");
    TestDir { path }
  }

  pub fn path(&self) -> &Path {
    &self.path
  }

  pub fn join(&self, rest: &str) -> PathBuf {
    self.path.join(rest)
  }
}

impl Drop for TestDir {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.path);
  }
}

/// The program and arguments that run `program` with the network forbidden.
/// Unix sockets under `allow_dir` stay allowed.
pub fn guarded(program: &Path, args: &[&str], allow_dir: &Path) -> (OsString, Vec<OsString>) {
  let mut rest: Vec<OsString> = args.iter().map(OsString::from).collect();
  if cfg!(target_os = "macos") {
    let dir = allow_dir.display();
    let profile = format!(
      "(version 1)(allow default)(deny network* (with send-signal SIGKILL))\
       (allow network* (local unix-socket (subpath \"{dir}\")))\
       (allow network* (remote unix-socket (subpath \"{dir}\")))"
    );
    let mut all = vec![
      OsString::from("-p"),
      OsString::from(profile),
      program.as_os_str().to_owned(),
    ];
    all.append(&mut rest);
    (OsString::from("sandbox-exec"), all)
  } else {
    // On Linux the proof is the strace run in tests/no_network.rs.
    (program.as_os_str().to_owned(), rest)
  }
}

/// A `Command` for `program` with the network forbidden.
pub fn guarded_command(program: &Path, args: &[&str], allow_dir: &Path) -> Command {
  let (program, args) = guarded(program, args, allow_dir);
  let mut cmd = Command::new(program);
  cmd.args(args);
  cmd
}

/// Waits until `check` returns true, looking every 20 ms.
pub fn wait_until(what: &str, timeout: Duration, mut check: impl FnMut() -> bool) {
  let end = Instant::now() + timeout;
  while Instant::now() < end {
    if check() {
      return;
    }
    std::thread::sleep(Duration::from_millis(20));
  }
  panic!("timed out after {timeout:?} waiting for: {what}");
}

/// A program running on a PTY that the test owns, with its Screen.
pub struct Term {
  pub pty: Pty,
  pub screen: Screen,
  rx: Receiver<Vec<u8>>,
  writer: File,
}

impl Term {
  pub fn start(
    program: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    dir: &TestDir,
    rows: u16,
    cols: u16,
  ) -> Term {
    let (program, args) = guarded(program, args, dir.path());
    let env: Vec<(String, String)> = env
      .iter()
      .map(|(k, v)| (k.to_string(), v.to_string()))
      .collect();
    let helper = kevin_bin();
    let pty = Pty::spawn(&Spawn {
      helper: &helper,
      program: &program,
      args: &args,
      cwd: dir.path(),
      env: &env,
      rows,
      cols,
    })
    .expect("start on a pty");
    let mut reader = pty.reader().expect("reader");
    let writer = pty.writer().expect("writer");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
      let mut buf = [0u8; 8192];
      loop {
        match reader.read(&mut buf) {
          Ok(0) | Err(_) => return,
          Ok(n) => {
            if tx.send(buf[..n].to_vec()).is_err() {
              return;
            }
          }
        }
      }
    });
    Term {
      pty,
      screen: Screen::new(rows, cols, 200),
      rx,
      writer,
    }
  }

  /// Reads output for up to `wait`. Returns false when nothing came.
  fn read_some(&mut self, wait: Duration) -> bool {
    match self.rx.recv_timeout(wait) {
      Ok(bytes) => {
        let reply = self.screen.feed(&bytes);
        if !reply.is_empty() {
          let _ = self.writer.write_all(&reply);
        }
        true
      }
      Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => false,
    }
  }

  /// Waits until the Screen satisfies `check`. Panics with the Screen text on timeout.
  pub fn wait_for(&mut self, what: &str, timeout: Duration, check: impl Fn(&Screen) -> bool) {
    let end = Instant::now() + timeout;
    loop {
      if check(&self.screen) {
        return;
      }
      if Instant::now() >= end {
        panic!(
          "timed out after {timeout:?} waiting for: {what}\n--- screen ---\n{}\n--------------",
          self.screen.text()
        );
      }
      if !self.read_some(Duration::from_millis(20)) && !self.pty.alive() {
        std::thread::sleep(Duration::from_millis(10));
      }
      self.pty.try_wait();
    }
  }

  /// Waits until the given text is on the Screen.
  pub fn wait_for_text(&mut self, text: &str, timeout: Duration) {
    self.wait_for(&format!("{text:?} on screen"), timeout, |screen| {
      screen.text().contains(text)
    });
  }

  pub fn type_text(&mut self, text: &str) {
    self
      .writer
      .write_all(text.as_bytes())
      .expect("type into the pty");
  }

  /// Types raw bytes, as one write. A terminal sends a key's bytes together.
  pub fn writer_bytes(&mut self, bytes: &[u8]) {
    self.writer.write_all(bytes).expect("type into the pty");
  }

  pub fn resize(&mut self, rows: u16, cols: u16) {
    self.pty.resize(rows, cols).expect("resize");
    self.screen.resize(rows, cols);
  }

  /// Waits for the program to end, still reading its output.
  pub fn wait_exit(&mut self, timeout: Duration) -> ExitStatus {
    let end = Instant::now() + timeout;
    loop {
      if let Some(status) = self.pty.try_wait() {
        while self.read_some(Duration::from_millis(30)) {}
        return status;
      }
      if Instant::now() >= end {
        panic!(
          "still running after {timeout:?}\n--- screen ---\n{}\n--------------",
          self.screen.text()
        );
      }
      self.read_some(Duration::from_millis(20));
    }
  }
}
