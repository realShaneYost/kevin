//! Opening a pseudo-terminal and starting a child on it, without `unsafe`.
//!
//! The child is started through a hidden first step, `kevin __pty-exec`. That
//! step runs with the PTY as its stdin, stdout and stderr. It makes itself a
//! session leader, takes the PTY as its controlling terminal and then replaces
//! itself with the real command. So the child's process id is also its process
//! group id, and one signal to the group reaches everything it started.

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};

use rustix::process::{Pid, Signal};
use rustix::termios::Winsize;

/// The hidden subcommand that [`exec_step`] implements.
pub const EXEC_STEP: &str = "__pty-exec";
/// What the hidden step prints when it cannot start the command.
pub const EXEC_FAILED_MARK: &str = "kevin: cannot start";
/// The exit code the hidden step uses when it cannot start the command.
pub const EXEC_FAILED_CODE: i32 = 127;

/// Everything needed to start one child on a new PTY.
pub struct Spawn<'a> {
  /// The binary that runs the hidden step: the `kevin` binary itself.
  pub helper: &'a Path,
  pub program: &'a OsStr,
  pub args: &'a [OsString],
  pub cwd: &'a Path,
  /// Added to the inherited environment.
  pub env: &'a [(String, String)],
  pub rows: u16,
  pub cols: u16,
}

/// A running child and the manager's end of its PTY.
///
/// Dropping it while the child has not been reaped kills the child's whole
/// process group, so a panic or an early return cannot leave an agent behind.
pub struct Pty {
  master: OwnedFd,
  child: Child,
  status: Option<ExitStatus>,
}

fn winsize(rows: u16, cols: u16) -> Winsize {
  Winsize {
    ws_row: rows.max(1),
    ws_col: cols.max(1),
    ws_xpixel: 0,
    ws_ypixel: 0,
  }
}

impl Pty {
  /// Opens a PTY and starts the child on it.
  pub fn spawn(spec: &Spawn<'_>) -> io::Result<Pty> {
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    // The child must not inherit the manager's end.
    rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC)?;
    grantpt(&master)?;
    unlockpt(&master)?;
    let name = ptsname(&master, Vec::new())?;
    let path = name.to_str().map_err(io::Error::other)?;
    let slave = OpenOptions::new().read(true).write(true).open(path)?;
    // On macOS the size can only be set once the child's end is open.
    rustix::termios::tcsetwinsize(&slave, winsize(spec.rows, spec.cols))?;

    let mut cmd = Command::new(spec.helper);
    cmd.arg(EXEC_STEP).arg(spec.program).args(spec.args);
    cmd.current_dir(spec.cwd);
    for (key, value) in spec.env {
      cmd.env(key, value);
    }
    cmd.stdin(Stdio::from(slave.try_clone()?));
    cmd.stdout(Stdio::from(slave.try_clone()?));
    cmd.stderr(Stdio::from(slave));
    let child = cmd.spawn()?;
    // `cmd` holds the manager's copies of the child's end. Dropping them here
    // means the PTY reports end-of-file once the child side is fully closed.
    drop(cmd);
    Ok(Pty {
      master,
      child,
      status: None,
    })
  }

  /// The child's process id, which is also its process group id.
  pub fn pid(&self) -> u32 {
    self.child.id()
  }

  /// A handle for reading what the child prints. Reads block.
  pub fn reader(&self) -> io::Result<File> {
    Ok(File::from(self.master.try_clone()?))
  }

  /// A handle for typing into the child. Writes can block.
  pub fn writer(&self) -> io::Result<File> {
    Ok(File::from(self.master.try_clone()?))
  }

  /// Tells the child its terminal has a new size.
  pub fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
    rustix::termios::tcsetwinsize(&self.master, winsize(rows, cols))?;
    Ok(())
  }

  /// Checks whether the child has ended, without waiting. Once it returns
  /// `Some`, the child has been reaped and its process id may be reused.
  pub fn try_wait(&mut self) -> Option<ExitStatus> {
    if self.status.is_none() {
      match self.child.try_wait() {
        Ok(Some(status)) => self.status = Some(status),
        Ok(None) => {}
        Err(e) => log::warn!("waiting on pid {} failed: {e}", self.child.id()),
      }
    }
    self.status
  }

  /// True until the child has been reaped.
  pub fn alive(&self) -> bool {
    self.status.is_none()
  }

  /// Sends a signal to the child's whole process group. Does nothing once the
  /// child has been reaped, because the group id could by then belong to
  /// something else.
  pub fn signal_group(&self, signal: Signal) {
    if self.status.is_some() {
      return;
    }
    if let Some(pid) = Pid::from_raw(self.child.id() as i32)
      && let Err(e) = rustix::process::kill_process_group(pid, signal)
    {
      log::debug!("signal {signal:?} to group {} failed: {e}", self.child.id());
    }
  }
}

impl Drop for Pty {
  fn drop(&mut self) {
    if self.status.is_none() {
      self.signal_group(Signal::KILL);
      let _ = self.child.wait();
    }
  }
}

/// Sends a signal to one process. Used for stragglers found by their tag.
pub fn signal_pid(pid: u32, signal: Signal) {
  if let Some(pid) = Pid::from_raw(pid as i32) {
    let _ = rustix::process::kill_process(pid, signal);
  }
}

/// The body of the hidden `kevin __pty-exec <program> <args...>` step.
/// Never returns: it either becomes the program or exits with
/// [`EXEC_FAILED_CODE`].
pub fn exec_step(args: &[OsString]) -> ! {
  let Some((program, rest)) = args.split_first() else {
    eprintln!("{EXEC_FAILED_MARK}: no command given");
    std::process::exit(EXEC_FAILED_CODE);
  };
  if let Err(e) = rustix::process::setsid() {
    eprintln!(
      "{EXEC_FAILED_MARK} {}: setsid: {e}",
      program.to_string_lossy()
    );
    std::process::exit(EXEC_FAILED_CODE);
  }
  if let Err(e) = rustix::process::ioctl_tiocsctty(std::io::stdin()) {
    eprintln!(
      "{EXEC_FAILED_MARK} {}: controlling terminal: {e}",
      program.to_string_lossy()
    );
    std::process::exit(EXEC_FAILED_CODE);
  }
  let err = Command::new(program).args(rest).exec();
  eprintln!("{EXEC_FAILED_MARK} {}: {err}", program.to_string_lossy());
  std::process::exit(EXEC_FAILED_CODE);
}
