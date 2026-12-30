//! One agent: its process, its Screen, its state and how it is closed.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::time::{Duration, SystemTime};

use rustix::process::Signal;

use crate::manager::Event;
use crate::manager::findings::{self, Stamp, Watch};
use crate::manager::procs::TagScan;
use crate::manager::pty::{self, Pty, Spawn};
use crate::manager::screen::Screen;
use crate::manager::status::{Patterns, State, Timing, Tracker};
use crate::manager::telemetry::History;
use crate::paths;

/// How many chunks of output may wait for the main loop. When it is full the
/// reader thread blocks, the PTY fills up and the agent's own writes block.
/// That is how a real terminal slows a noisy program.
const CHUNKS_QUEUED: usize = 64;
const CHUNK_BYTES: usize = 8192;
/// How much output of one agent is parsed in one pass of the main loop.
pub const PARSE_BUDGET: usize = 128 * 1024;
/// How long processes left behind by an ended agent get between `SIGTERM`
/// and `SIGKILL`.
const STRAGGLER_GRACE: Duration = Duration::from_secs(2);
/// How long the last output of an ended process is waited for. It normally
/// arrives at once. It never arrives when something the agent started still
/// holds the terminal open.
const EXIT_DRAIN: Duration = Duration::from_millis(400);

/// What is needed to start an agent.
pub struct Start {
  pub id: u64,
  pub number: usize,
  pub name: String,
  pub tag: String,
  pub task: String,
  pub claims: Vec<String>,
  pub findings_rel: String,
  pub findings_abs: PathBuf,
  pub cwd: PathBuf,
  pub rows: u16,
  pub cols: u16,
  pub scrollback: usize,
  /// The manager's clock.
  pub now: Duration,
  /// Where raw output is recorded, when `debug.record_pty` is on.
  pub record: Option<PathBuf>,
  /// The export file the agent CLI was told to write, when token counts are on.
  pub export: Option<PathBuf>,
}

/// The command line for an agent.
pub struct CommandLine {
  pub helper: PathBuf,
  pub program: PathBuf,
  pub args: Vec<OsString>,
  pub env: Vec<(String, String)>,
  /// For `task_delivery = "type"`: the text to paste once the agent is ready.
  pub type_task: Option<String>,
}

/// The settings a tick needs.
pub struct TickCtx<'a> {
  pub timing: Timing,
  pub patterns: &'a Patterns,
  pub done_grace: Duration,
  pub auto_close: bool,
  pub exit_input: &'a str,
  pub wrap_up_timeout: Duration,
  pub exit_timeout: Duration,
  pub term_timeout: Duration,
  pub type_after_quiet: Duration,
}

/// What a request to close an agent set off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
  /// Nothing new: it has ended, or is on its way out already.
  Nothing,
  /// It was asked to bring its findings file up to date first.
  WrappingUp,
  /// It was asked to leave, or signalled.
  Leaving,
}

/// What stands for the findings path in `close.wrap_up_input`.
const FINDINGS_SLOT: &str = "{findings_path}";
/// The remarks shown with a done agent that was given more work.
const NOTE_FOLLOW_UP: &str = "more work since its findings";
const NOTE_WRAPPING_UP: &str = "updating its findings";
const NOTE_NOT_UPDATED: &str = "findings not updated";

/// Follows what the user types on an agent's input line, to tell a line of
/// work from an empty line and from a command of the CLI's own, such as
/// `/usage`. Only the first character and a rough length are kept.
#[derive(Debug, Default)]
struct TypedLine {
  chars: usize,
  command: bool,
}

impl TypedLine {
  /// Takes the bytes of one key or one paste. Returns true when they
  /// submit a line that is work for the model.
  fn feed(&mut self, bytes: &[u8]) -> bool {
    const PASTE_START: &[u8] = b"\x1b[200~";
    const PASTE_END: &[u8] = b"\x1b[201~";
    let (body, pasted) = match bytes.strip_prefix(PASTE_START) {
      Some(rest) => (rest.strip_suffix(PASTE_END).unwrap_or(rest), true),
      // An arrow or another key that is an escape sequence.
      None if bytes.len() > 1 && bytes[0] == 0x1b => return false,
      None => (bytes, false),
    };
    let mut work = false;
    for &byte in body {
      match byte {
        // Inside a bracketed paste a line break is text.
        b'\r' | b'\n' if !pasted => {
          work |= self.chars > 0 && !self.command;
          *self = TypedLine::default();
        }
        // Backspace.
        0x7f | 0x08 => {
          self.chars = self.chars.saturating_sub(1);
          if self.chars == 0 {
            self.command = false;
          }
        }
        // ctrl-c and ctrl-u empty the line.
        0x03 | 0x15 => *self = TypedLine::default(),
        byte if byte < 0x20 && !pasted => {}
        // The bytes after the first of one character.
        0x80..=0xbf => {}
        byte => {
          if self.chars == 0 {
            self.command = byte == b'/';
          }
          self.chars += 1;
        }
      }
    }
    work
  }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CloseStage {
  /// The wrap-up is typed as soon as the agent's screen holds still: a
  /// line typed into a turn that is still going on may be lost.
  WrapUpDue(Duration),
  /// The wrap-up was typed. The findings file is being waited for.
  WrappingUp(Duration),
  /// `exit_input` was typed.
  Asked(Duration),
  /// `SIGTERM` was sent.
  Termed(Duration),
  /// `SIGKILL` was sent.
  Killed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Sweep {
  /// The agent's process has not ended yet.
  NotYet,
  /// Looking for processes the agent left behind. They got `SIGTERM` at the given time.
  Looking { since: Duration },
  /// Nothing of this agent is left.
  Clean,
}

pub struct Agent {
  pub id: u64,
  /// Fixed at spawn. The digit that attaches to this agent.
  pub number: usize,
  pub name: String,
  /// The value of `KEVIN_AGENT_ID` in the agent's environment.
  pub tag: String,
  /// The caller's task, without the preamble.
  pub task: String,
  pub claims: Vec<String>,
  pub findings_rel: String,
  pub findings_abs: PathBuf,
  pub cwd: PathBuf,
  pub started: Duration,
  pub started_wall: SystemTime,
  /// Local start time, `HH:MM`.
  pub started_clock: String,
  pub ended: Option<Duration>,
  pub pid: Option<u32>,
  pub exit_code: Option<i32>,
  pub exit_signal: Option<i32>,
  /// A short remark shown with the state, such as "closed by you".
  pub note: Option<String>,
  pub screen: Screen,
  /// Output rate, CPU and memory over time.
  pub telemetry: History,
  /// The local time the process ended, as `HH:MM`.
  pub ended_clock: Option<String>,
  pub closed_by_user: bool,
  /// The export file token counts are read from, if there is one.
  pub export: Option<PathBuf>,
  /// True while that file is being read. The manager clears it when it
  /// has asked for the last read.
  pub export_watched: bool,
  /// True once what the agent used is in the totals of the day.
  pub usage_counted: bool,
  /// True when the user gave the agent more work after it wrote its
  /// findings, so the file no longer covers everything it did.
  pub follow_up: bool,
  /// What the user has typed on the agent's current line.
  typed: TypedLine,
  /// True once the findings file was seen finished.
  has_findings: bool,
  /// The wrap-up line, until it is typed.
  wrap_line: Option<String>,
  /// The findings file as it was when the wrap-up was typed.
  wrap_before: Option<Stamp>,
  wrap_watch: Watch,
  tracker: Tracker,
  pty: Option<Pty>,
  bytes: Option<Receiver<Vec<u8>>>,
  input: Option<Sender<Vec<u8>>>,
  close: Option<CloseStage>,
  sweep: Sweep,
  pending_exit: Option<(ExitStatus, Duration)>,
  logged_state: State,
  watch: Watch,
  type_task: Option<String>,
  record: Option<File>,
}

impl Agent {
  /// Starts the agent's process. When that fails the agent is returned in
  /// the `failed` state with the reason in its note.
  pub fn start(
    start: Start,
    command: Result<CommandLine, String>,
    events: &Sender<Event>,
  ) -> Agent {
    let mut agent = Agent {
      id: start.id,
      number: start.number,
      name: start.name,
      tag: start.tag,
      task: start.task,
      claims: start.claims,
      findings_rel: start.findings_rel,
      findings_abs: start.findings_abs,
      cwd: start.cwd,
      started: start.now,
      started_wall: SystemTime::now(),
      started_clock: crate::paths::clock_hm(),
      ended: None,
      pid: None,
      exit_code: None,
      exit_signal: None,
      note: None,
      screen: Screen::new(start.rows, start.cols, start.scrollback),
      closed_by_user: false,
      export: start.export,
      export_watched: false,
      usage_counted: false,
      follow_up: false,
      typed: TypedLine::default(),
      has_findings: false,
      wrap_line: None,
      wrap_before: None,
      wrap_watch: Watch::default(),
      tracker: Tracker::new(start.now),
      telemetry: History::new(start.now),
      ended_clock: None,
      pty: None,
      bytes: None,
      input: None,
      close: None,
      sweep: Sweep::NotYet,
      pending_exit: None,
      logged_state: State::Starting,
      watch: Watch::default(),
      type_task: None,
      record: None,
    };
    let command = match command {
      Ok(command) => command,
      Err(reason) => {
        agent.fail(reason, start.now);
        return agent;
      }
    };
    let spawned = Pty::spawn(&Spawn {
      helper: &command.helper,
      program: command.program.as_os_str(),
      args: &command.args,
      cwd: &agent.cwd,
      env: &command.env,
      rows: start.rows,
      cols: start.cols,
    })
    .and_then(|pty| Ok((pty.reader()?, pty.writer()?, pty)));
    let (reader, writer, pty) = match spawned {
      Ok(parts) => parts,
      Err(e) => {
        agent.fail(
          format!("could not start {}: {e}", command.program.display()),
          start.now,
        );
        return agent;
      }
    };
    agent.pid = Some(pty.pid());
    agent.pty = Some(pty);
    agent.type_task = command.type_task;
    if agent.export.is_some() {
      agent.telemetry.expect_usage();
    }
    if let Some(path) = start.record {
      match File::create(&path) {
        Ok(file) => {
          // Raw output can hold anything the agent printed.
          let _ = crate::paths::make_private(&path);
          agent.record = Some(file);
        }
        Err(e) => log::warn!("cannot record to {}: {e}", path.display()),
      }
    }

    let (bytes_tx, bytes_rx) = mpsc::sync_channel(CHUNKS_QUEUED);
    agent.bytes = Some(bytes_rx);
    let wake = Arc::new(AtomicBool::new(false));
    start_reader(reader, agent.id, bytes_tx, wake, events.clone());

    let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
    agent.input = Some(input_tx);
    std::thread::spawn(move || {
      let mut writer = writer;
      // Blocking writes happen here, never on the main loop, so an agent
      // that has stopped reading cannot freeze the UI.
      for bytes in input_rx {
        if writer.write_all(&bytes).is_err() {
          return;
        }
      }
    });
    log::info!(
      "agent {} started, pid {}",
      agent.name,
      agent.pid.unwrap_or(0)
    );
    agent
  }

  fn fail(&mut self, reason: String, now: Duration) {
    log::warn!("agent {} failed to start: {reason}", self.name);
    self.tracker.on_failed();
    self.note = Some(reason);
    self.ended = Some(now);
    self.sweep = Sweep::Clean;
    self.log_state();
  }

  pub fn state(&self) -> State {
    self.tracker.state()
  }

  /// Writes each change of state to the log, once. The log is how the
  /// waiting patterns are tuned, and how the tests see states that pass quickly.
  fn log_state(&mut self) {
    let state = self.state();
    if state != self.logged_state {
      log::info!(
        "agent {}: {} -> {}",
        self.name,
        self.logged_state.as_str(),
        state.as_str()
      );
      self.logged_state = state;
    }
  }

  /// The agent's Screen as text. Once the agent has ended, this is its last
  /// full-screen view, not the emptied terminal it left behind.
  pub fn shown_lines(&self) -> Vec<String> {
    if self.alive() {
      self.screen.lines()
    } else {
      self.screen.final_lines()
    }
  }

  /// The last `count` shown lines that are not empty.
  pub fn shown_tail(&self, count: usize) -> Vec<String> {
    let lines: Vec<String> = self
      .shown_lines()
      .into_iter()
      .filter(|l| !l.trim().is_empty())
      .collect();
    lines[lines.len().saturating_sub(count)..].to_vec()
  }

  /// Looks right now for processes the ended agent left behind. True when
  /// nothing of it is left.
  pub fn settle(&mut self, now: Duration, scan: &mut TagScan<'_>) -> bool {
    if !self.alive() && self.pending_exit.is_none() {
      self.sweep_stragglers(now, scan);
    }
    self.gone()
  }

  /// True while the agent's process has not been reaped.
  pub fn alive(&self) -> bool {
    self.pty.as_ref().is_some_and(Pty::alive)
  }

  /// True when the process has ended and nothing it started is left.
  pub fn gone(&self) -> bool {
    !self.alive() && self.pending_exit.is_none() && self.sweep == Sweep::Clean
  }

  pub fn running_secs(&self, now: Duration) -> u64 {
    self
      .ended
      .unwrap_or(now)
      .saturating_sub(self.started)
      .as_secs()
  }

  /// Seconds since the screen text last changed.
  pub fn last_output_secs(&self, now: Duration) -> u64 {
    self
      .ended
      .unwrap_or(now)
      .saturating_sub(self.tracker.last_change())
      .as_secs()
  }

  /// Seconds the agent has been waiting for the user, while it is.
  pub fn waiting_secs(&self, now: Duration) -> Option<u64> {
    self
      .tracker
      .waiting_since()
      .map(|since| now.saturating_sub(since).as_secs())
  }

  /// Types bytes into the agent's terminal. Returns false when it has ended.
  pub fn write(&self, bytes: &[u8]) -> bool {
    match (&self.input, self.alive()) {
      (Some(input), true) => input.send(bytes.to_vec()).is_ok(),
      _ => false,
    }
  }

  /// Types what the user typed: keys while attached, a paste, `kevin send`.
  /// A line submitted to a done agent is more work, and the findings file
  /// does not know about it.
  pub fn type_in(&mut self, bytes: &[u8]) -> bool {
    let work = self.typed.feed(bytes);
    if work && self.state() == State::Done && self.close.is_none() && self.alive() {
      if !self.follow_up {
        log::info!("agent {}: given more work after its findings", self.name);
      }
      self.follow_up = true;
      self.note = Some(NOTE_FOLLOW_UP.to_string());
    }
    self.write(bytes)
  }

  /// Types a text and Enter, the way a paste arrives. Returns the bytes sent.
  fn submit(&self, text: &str) -> usize {
    let mut bytes = Vec::new();
    if self.screen.bracketed_paste() {
      bytes.extend_from_slice(b"\x1b[200~");
      bytes.extend_from_slice(text.as_bytes());
      bytes.extend_from_slice(b"\x1b[201~");
    } else {
      // Without bracketed paste every newline would submit a line.
      bytes.extend_from_slice(text.replace(['\r', '\n'], " ").as_bytes());
    }
    bytes.push(b'\r');
    self.write(&bytes);
    bytes.len()
  }

  pub fn resize(&mut self, rows: u16, cols: u16) {
    // An agent that has ended keeps its last screen as it was: a smaller
    // size would cut text off for good.
    if self.screen.size() == (rows, cols) || self.ended.is_some() {
      return;
    }
    if let Some(pty) = &self.pty
      && pty.alive()
      && let Err(e) = pty.resize(rows, cols)
    {
      log::debug!("resize of {} failed: {e}", self.name);
    }
    self.screen.resize(rows, cols);
  }

  /// Parses output that has arrived, up to a budget. Returns true when more
  /// is still queued.
  pub fn pump(&mut self, now: Duration) -> bool {
    let more = self.pump_some(now);
    self.log_state();
    more
  }

  fn pump_some(&mut self, now: Duration) -> bool {
    let Some(bytes) = &self.bytes else {
      return false;
    };
    let mut parsed = 0;
    loop {
      if parsed >= PARSE_BUDGET {
        return true;
      }
      match bytes.try_recv() {
        Ok(chunk) => {
          parsed += chunk.len();
          let lines_before = self.screen.newlines;
          let reply = self.screen.feed(&chunk);
          self
            .telemetry
            .add_lines(now, self.screen.newlines - lines_before);
          if !reply.is_empty() {
            self.write(&reply);
          }
          if let Some(record) = &mut self.record {
            let _ = record.write_all(&chunk);
          }
          self.tracker.on_output(now);
        }
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Disconnected) => {
          self.bytes = None;
          return false;
        }
      }
    }
  }

  /// Notices that the process has ended. The end is only acted on once the
  /// reader thread has delivered the last output, so that what the process
  /// printed just before it ended is on the Screen.
  pub fn check_process(&mut self, now: Duration) {
    if let Some(pty) = &mut self.pty
      && pty.alive()
      && let Some(status) = pty.try_wait()
    {
      self.pending_exit = Some((status, now));
    }
    if let Some((status, at)) = self.pending_exit {
      while self.pump(now) {}
      if self.bytes.is_none() || now.saturating_sub(at) >= EXIT_DRAIN {
        self.pending_exit = None;
        self.on_process_end(status, now);
      }
    }
    self.log_state();
  }

  /// Starts closing the agent. A done agent is asked to leave with
  /// `exit_input`. Any other agent gets `SIGTERM` at once, because typing
  /// `/exit` into a question could be taken as the answer (plan D5).
  ///
  /// With `wrap_up`, a done agent that was given more work is first asked
  /// to bring its findings file up to date, and leaves when it has. Asking
  /// again while that is going on does not wait for it.
  pub fn begin_close(
    &mut self,
    now: Duration,
    exit_input: &str,
    wrap_up: Option<&str>,
    scan: &mut TagScan<'_>,
  ) -> Closing {
    let wrapping_up = self.wrapping_up();
    if !self.alive() || (self.close.is_some() && !wrapping_up) {
      return Closing::Nothing;
    }
    if self.state() != State::Done {
      self.terminate(now, scan);
      return Closing::Leaving;
    }
    if wrapping_up {
      log::info!("agent {}: not waiting for its findings", self.name);
      self.ask_to_leave(now, exit_input);
      return Closing::Leaving;
    }
    match wrap_up.filter(|line| self.follow_up && !line.trim().is_empty()) {
      Some(line) => {
        log::info!("agent {}: asked to update its findings", self.name);
        self.wrap_line = Some(line.replace(FINDINGS_SLOT, &self.findings_rel));
        self.note = Some(NOTE_WRAPPING_UP.to_string());
        self.close = Some(CloseStage::WrapUpDue(now));
        Closing::WrappingUp
      }
      None => {
        self.ask_to_leave(now, exit_input);
        Closing::Leaving
      }
    }
  }

  /// True while the agent is bringing its findings up to date before it closes.
  pub fn wrapping_up(&self) -> bool {
    matches!(
      self.close,
      Some(CloseStage::WrapUpDue(_) | CloseStage::WrappingUp(_))
    )
  }

  /// Types the wrap-up once the agent is idle: done, its screen still, and
  /// not at a question.
  fn type_wrap_up(&mut self, since: Duration, now: Duration, ctx: &TickCtx<'_>) {
    let still = now.saturating_sub(self.tracker.last_change());
    let idle = self.state() == State::Done
      && still >= ctx.type_after_quiet
      && !ctx.patterns.matches(&self.screen);
    if !idle {
      if now.saturating_sub(since) >= ctx.wrap_up_timeout {
        self.give_up_wrap_up("it did not come to rest");
      }
      return;
    }
    let Some(line) = self.wrap_line.take() else {
      self.close = None;
      return;
    };
    log::info!("agent {}: typing the wrap-up", self.name);
    self.wrap_before = findings::stamp(&self.findings_abs);
    self.wrap_watch = Watch::default();
    self.submit(&line);
    self.close = Some(CloseStage::WrappingUp(now));
  }

  /// The agent stays open. Closing it again does not ask a second time.
  fn give_up_wrap_up(&mut self, why: &str) {
    log::warn!(
      "agent {}: its findings were not updated: {why}. It stays open",
      self.name
    );
    self.close = None;
    self.wrap_line = None;
    self.follow_up = false;
    self.note = Some(NOTE_NOT_UPDATED.to_string());
  }

  fn ask_to_leave(&mut self, now: Duration, exit_input: &str) {
    log::info!("agent {}: sending the exit input", self.name);
    self.write(exit_input.as_bytes());
    self.close = Some(CloseStage::Asked(now));
  }

  /// While the wrap-up is going on: leaves once the findings file has been
  /// written again and has held still, gives up after the timeout.
  fn check_wrap_up(&mut self, since: Duration, now: Duration, ctx: &TickCtx<'_>) {
    let written_again =
      findings::stamp(&self.findings_abs).is_some_and(|stamp| Some(stamp) != self.wrap_before);
    let grace = ctx.done_grace;
    if written_again
      && self
        .wrap_watch
        .check(&self.findings_abs, SystemTime::UNIX_EPOCH, now, grace)
    {
      log::info!("agent {}: findings file is up to date", self.name);
      self.follow_up = false;
      self.note = None;
      self.ask_to_leave(now, ctx.exit_input);
    } else if now.saturating_sub(since) >= ctx.wrap_up_timeout {
      self.give_up_wrap_up("the file was not saved again in time");
    }
  }

  fn signal_all(&self, signal: Signal, scan: &mut TagScan<'_>) {
    if let Some(pty) = &self.pty {
      pty.signal_group(signal);
    }
    // Processes the agent moved out of its group still carry its tag.
    for pid in scan.pids(&self.tag) {
      if Some(pid) != self.pid {
        pty::signal_pid(pid, signal);
      }
    }
  }

  fn terminate(&mut self, now: Duration, scan: &mut TagScan<'_>) {
    log::info!("agent {}: SIGTERM to its process group", self.name);
    self.signal_all(Signal::TERM, scan);
    self.close = Some(CloseStage::Termed(now));
  }

  /// Stops the agent's processes immediately.
  pub fn kill(&mut self, scan: &mut TagScan<'_>) {
    if self.alive() {
      log::info!("agent {}: SIGKILL to its process group", self.name);
      self.signal_all(Signal::KILL, scan);
      self.close = Some(CloseStage::Killed);
    }
  }

  /// Everything that depends on time. Called once per tick.
  pub fn tick(&mut self, now: Duration, ctx: &TickCtx<'_>, scan: &mut TagScan<'_>) {
    self.check_process(now);

    if self.alive() {
      self.telemetry.advance(now);
      if self.screen.take_change() {
        self.tracker.on_screen_change(now);
      }
      let screen = &self.screen;
      let more_work = self.follow_up || self.wrapping_up();
      self
        .tracker
        .on_tick(now, ctx.timing, more_work, || ctx.patterns.matches(screen));

      // An agent that has its findings and stops at a question later stays
      // "needs input" until its screen moves on.
      let asking_again = self.has_findings && self.state() == State::NeedsInput;
      if self.state().is_running()
        && !asking_again
        && self
          .watch
          .check(&self.findings_abs, self.started_wall, now, ctx.done_grace)
      {
        if !self.has_findings {
          log::info!("agent {}: findings file is finished", self.name);
        }
        self.has_findings = true;
        self.tracker.on_findings();
      }
      if self.state() == State::Done && ctx.auto_close && self.close.is_none() {
        self.begin_close(now, ctx.exit_input, None, scan);
      }
      self.deliver_typed_task(now, ctx.type_after_quiet);

      match self.close {
        Some(CloseStage::WrapUpDue(since)) => self.type_wrap_up(since, now, ctx),
        Some(CloseStage::WrappingUp(since)) => self.check_wrap_up(since, now, ctx),
        Some(CloseStage::Asked(at)) if now.saturating_sub(at) >= ctx.exit_timeout => {
          self.terminate(now, scan)
        }
        Some(CloseStage::Termed(at)) if now.saturating_sub(at) >= ctx.term_timeout => {
          self.kill(scan)
        }
        _ => {}
      }
    } else {
      self.sweep_stragglers(now, scan);
    }
    self.log_state();
  }

  /// `task_delivery = "type"`: paste the task once the agent has drawn its
  /// first screen and gone still.
  fn deliver_typed_task(&mut self, now: Duration, after_quiet: Duration) {
    if self.type_task.is_none() || self.state() == State::Starting {
      return;
    }
    if now.saturating_sub(self.tracker.last_change()) < after_quiet {
      return;
    }
    let Some(task) = self.type_task.take() else {
      return;
    };
    let sent = self.submit(&task);
    log::info!("agent {}: typing the task ({sent} bytes)", self.name);
  }

  fn on_process_end(&mut self, status: ExitStatus, now: Duration) {
    // A remark about its findings belongs to the time it was open.
    self.note = None;
    self.exit_code = status.code();
    self.ended = Some(now);
    self.ended_clock = Some(paths::clock_hm());
    self.telemetry.end(now);
    self.exit_signal = status.signal();
    self.close = None;
    self.input = None;
    self.sweep = Sweep::Looking { since: now };

    let failed_to_start = status.code() == Some(pty::EXEC_FAILED_CODE)
      && self.screen.text().contains(pty::EXEC_FAILED_MARK);
    if failed_to_start {
      self.tracker.on_failed();
      self.note = self
        .screen
        .lines()
        .into_iter()
        .find(|l| l.contains(pty::EXEC_FAILED_MARK));
    } else {
      let findings_exist = std::fs::metadata(&self.findings_abs)
        .and_then(|m| m.modified())
        .is_ok_and(|modified| modified + Duration::from_secs(2) >= self.started_wall);
      self.tracker.on_exit(findings_exist);
      if self.state() == State::Exited {
        self.note = Some(
          match (self.closed_by_user, status.code(), status.signal()) {
            (true, _, _) => "closed by you".to_string(),
            (false, Some(code), _) => format!("exit code {code}"),
            (false, None, Some(signal)) => format!("ended by signal {signal}"),
            (false, None, None) => "ended".to_string(),
          },
        );
      }
    }
    log::info!(
      "agent {} ended: {} ({})",
      self.name,
      self.state().as_str(),
      self.note.as_deref().unwrap_or("-")
    );
    // The process has been reaped. Dropping the handle closes kevin's end of the PTY.
    self.pty = None;
  }

  /// After the agent's process ended: find what it left behind and stop it.
  fn sweep_stragglers(&mut self, now: Duration, scan: &mut TagScan<'_>) {
    let Sweep::Looking { since } = self.sweep else {
      return;
    };
    if !scan.available() {
      self.sweep = Sweep::Clean;
      return;
    }
    let left = scan.pids(&self.tag);
    if left.is_empty() {
      self.sweep = Sweep::Clean;
      return;
    }
    let signal = if now.saturating_sub(since) >= STRAGGLER_GRACE {
      Signal::KILL
    } else {
      Signal::TERM
    };
    log::info!(
      "agent {}: {} process(es) left behind, sending {signal:?}: {left:?}",
      self.name,
      left.len()
    );
    for pid in left {
      pty::signal_pid(pid, signal);
    }
  }

  /// The last resort, for a manager that is going down right now: `SIGKILL`
  /// to the group and to everything that carries the tag.
  pub fn kill_everything(&mut self, scan: &mut TagScan<'_>) {
    self.signal_all(Signal::KILL, scan);
    // Dropping the handle kills the group once more and waits for the process.
    self.pty = None;
    self.sweep = Sweep::Clean;
  }
}

fn start_reader(
  mut reader: File,
  id: u64,
  bytes: SyncSender<Vec<u8>>,
  wake: Arc<AtomicBool>,
  events: Sender<Event>,
) {
  std::thread::spawn(move || {
    let mut buf = vec![0u8; CHUNK_BYTES];
    loop {
      match reader.read(&mut buf) {
        Ok(0) => break,
        Ok(n) => {
          if bytes.send(buf[..n].to_vec()).is_err() {
            return;
          }
          // One wake-up per burst is enough: the main loop drains everything.
          if !wake.swap(true, Ordering::SeqCst) {
            let _ = events.send(Event::PtyData(id, wake.clone()));
          }
        }
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
        Err(_) => break,
      }
    }
    // Dropped first, so the main loop sees the end of the output when it
    // handles the event.
    drop(bytes);
    let _ = events.send(Event::PtyEof(id));
  });
}

#[cfg(test)]
mod tests {
  use super::TypedLine;

  /// Feeds the keys one by one, the way they arrive while attached.
  fn keys(line: &mut TypedLine, keys: &[&[u8]]) -> bool {
    keys.iter().fold(false, |work, key| line.feed(key) | work)
  }

  #[test]
  fn a_typed_line_is_work() {
    let mut line = TypedLine::default();
    assert!(!keys(&mut line, &[b"a", b"l", b"s", b"o"]));
    assert!(line.feed(b"\r"));
    // The next line starts from nothing.
    assert!(!line.feed(b"\r"), "an empty line");
    // `kevin send` brings the whole line at once.
    assert!(line.feed(b"one more thing\r"));
    assert!(line.feed("gr\u{fc}n\r".as_bytes()));
  }

  #[test]
  fn a_command_of_the_cli_is_not_work() {
    let mut line = TypedLine::default();
    assert!(!line.feed(b"/usage\r"));
    assert!(!keys(&mut line, &[b"/", b"e", b"x", b"i", b"t", b"\r"]));
    // A slash further in is part of a sentence.
    assert!(line.feed(b"read src/main.rs\r"));
  }

  #[test]
  fn editing_keys_are_followed() {
    let mut line = TypedLine::default();
    // Typed, then taken back: the line is empty again.
    assert!(!keys(&mut line, &[b"a", b"b", b"\x7f", b"\x7f", b"\r"]));
    // A slash taken back, then a sentence.
    assert!(keys(&mut line, &[b"/", b"\x7f", b"g", b"o", b"\r"]));
    // ctrl-u and ctrl-c empty the line.
    assert!(!keys(&mut line, &[b"a", b"b", b"\x15", b"\r"]));
    assert!(!keys(&mut line, &[b"a", b"b", b"\x03", b"\r"]));
    // Arrow keys are not text.
    assert!(!keys(&mut line, &[b"\x1b[A", b"\x1bOB", b"\r"]));
  }

  #[test]
  fn a_paste_is_text_until_enter() {
    let mut line = TypedLine::default();
    // Line breaks inside a bracketed paste do not submit.
    assert!(!line.feed(b"\x1b[200~first\nsecond\x1b[201~"));
    assert!(line.feed(b"\r"));
    // A pasted command is still a command.
    assert!(!line.feed(b"\x1b[200~/usage\x1b[201~"));
    assert!(!line.feed(b"\r"));
    // Without bracketed paste every line break submits.
    assert!(line.feed(b"first\rsecond\r"));
  }
}
