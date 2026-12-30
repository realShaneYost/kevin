//! The fake agent: a small full-screen program that behaves like an agent CLI.
//!
//! It is the only thing kevin can be tested against on a machine without the
//! real agent CLI. It uses the alternate screen, a status line, a transcript
//! that scrolls inside a scroll region, and a prompt box. It follows a script.
//!
//! It reads its terminal as raw bytes and parses them itself, so the `keys`
//! step can show exactly which bytes arrived.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The line printed when the fake agent waits for an answer. The dev config
/// has a waiting pattern for it.
pub const WAITING_MARK: &str = "? waiting for input";
pub const DEFAULT_SCRIPT: &str = "work:5,finish";
/// The model the export file names.
pub const MODEL: &str = "fake-model-1";

const USAGE: &str = "\
fake-agent: a stand-in for a full-screen agent CLI, for testing kevin

Usage:
  fake-agent [--script STEPS] [--prompt-file FILE] [--findings FILE] [--export FILE]
             [--] [PROMPT...]

Steps, joined by commas:
  work:<secs>      print a line every half second
  ask:<text>       print the text and \"? waiting for input\", then wait for a line
  finish           write the findings file (KEVIN_FINDINGS), then idle at the prompt
  crash:<code>     exit at once with that code
  heavy:<secs>     start a child that burns CPU and memory
  spinner:<secs>   redraw one cell repeatedly without printing lines
  silent:<secs>    do nothing
  keys:<secs>      print every byte received, in hex
  paint            draw a card of colours, attributes and wide characters
  detach:<secs>    start a child in its own session that sleeps that long
  deaf             from here on ignore /exit, SIGTERM and SIGHUP
  forgetful        from here on leave the findings file alone when asked to update it

A line `script: <steps>` anywhere in the prompt also sets the script.
With no script it runs work:5,finish. Type /exit to quit.

At the idle prompt a line `script: <steps>` runs more steps. A line that asks
to update the findings file adds what was typed since to that file.

With --export it writes the conversation to FILE the way an agent CLI does
after each turn: one model call per step, one for every two seconds of work
and one for every line typed at it. The token counts in it are made up.
";

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
  Work(f64),
  Ask(String),
  Finish,
  Crash(i32),
  Heavy(f64),
  Spinner(f64),
  Silent(f64),
  Keys(f64),
  Paint,
  Detach(f64),
  Deaf,
  Forgetful,
}

/// Parses `work:3,ask:"which one?",finish`. Commas inside double quotes do
/// not split.
pub fn parse_script(text: &str) -> Result<Vec<Step>, String> {
  let mut parts = Vec::new();
  let mut current = String::new();
  let mut quoted = false;
  for c in text.trim().chars() {
    match c {
      '"' => quoted = !quoted,
      ',' if !quoted => parts.push(std::mem::take(&mut current)),
      _ => current.push(c),
    }
  }
  if quoted {
    return Err("unclosed quote in script".to_string());
  }
  parts.push(current);

  let mut steps = Vec::new();
  for part in parts {
    let part = part.trim();
    if part.is_empty() {
      continue;
    }
    let (name, value) = match part.split_once(':') {
      Some((name, value)) => (name.trim(), Some(value.trim())),
      None => (part, None),
    };
    let secs = || -> Result<f64, String> {
      let raw = value.ok_or_else(|| format!("{name} needs a number of seconds, like {name}:2"))?;
      let secs: f64 = raw
        .parse()
        .map_err(|_| format!("{name}: {raw:?} is not a number"))?;
      if secs.is_finite() && secs >= 0.0 {
        Ok(secs)
      } else {
        Err(format!("{name}: {raw:?} is out of range"))
      }
    };
    steps.push(match name {
      "work" => Step::Work(secs()?),
      "heavy" => Step::Heavy(secs()?),
      "spinner" => Step::Spinner(secs()?),
      "silent" => Step::Silent(secs()?),
      "keys" => Step::Keys(secs()?),
      "detach" => Step::Detach(secs()?),
      "ask" => Step::Ask(
        value
          .filter(|v| !v.is_empty())
          .ok_or("ask needs a question, like ask:Which one?")?
          .to_string(),
      ),
      "crash" => {
        let raw = value.ok_or("crash needs an exit code, like crash:3")?;
        Step::Crash(
          raw
            .parse()
            .map_err(|_| format!("crash: {raw:?} is not an exit code"))?,
        )
      }
      "finish" => Step::Finish,
      "paint" => Step::Paint,
      "deaf" => Step::Deaf,
      "forgetful" => Step::Forgetful,
      other => return Err(format!("unknown step {other:?}")),
    });
  }
  if steps.is_empty() {
    return Err("the script is empty".to_string());
  }
  Ok(steps)
}

/// The script a task carries: the rest of the first line that contains
/// `script:`. So a task can end in `... script: work:3,finish`.
pub fn script_from_task(task: &str) -> Option<&str> {
  task
    .lines()
    .find_map(|line| line.split_once("script:"))
    .map(|(_, script)| script.trim())
}

/// The caller's own task: the text after the preamble's `Task:` line if there
/// is one. Returns its first line that says something, without any script.
pub fn task_headline(task: &str) -> &str {
  let body = match task.rfind("\nTask:\n") {
    Some(at) => &task[at + "\nTask:\n".len()..],
    None => task,
  };
  body
    .lines()
    .map(without_script)
    .find(|l| !l.is_empty())
    .unwrap_or("")
}

/// A line of a task without the script it may carry.
fn without_script(line: &str) -> &str {
  line
    .split_once("script:")
    .map_or(line, |(before, _)| before)
    .trim()
}

impl Step {
  fn label(&self) -> String {
    match self {
      Step::Work(s) => format!("work:{s}"),
      Step::Ask(_) => "ask".to_string(),
      Step::Finish => "finish".to_string(),
      Step::Crash(c) => format!("crash:{c}"),
      Step::Heavy(s) => format!("heavy:{s}"),
      Step::Spinner(s) => format!("spinner:{s}"),
      Step::Silent(s) => format!("silent:{s}"),
      Step::Keys(s) => format!("keys:{s}"),
      Step::Paint => "paint".to_string(),
      Step::Detach(s) => format!("detach:{s}"),
      Step::Deaf => "deaf".to_string(),
      Step::Forgetful => "forgetful".to_string(),
    }
  }
}

#[derive(Debug, Default, PartialEq)]
struct Options {
  prompt: Option<String>,
  script: Option<String>,
  findings: Option<PathBuf>,
  export: Option<PathBuf>,
}

/// The export file of an agent CLI, in the Agent Trajectory Interchange
/// Format: the conversation step by step, and what each call of the model
/// used. The numbers are made up, and the same for the same script.
struct Export {
  path: PathBuf,
  steps: Vec<Value>,
  calls: u64,
  prompt: u64,
  completion: u64,
  cached: u64,
}

impl Export {
  fn new(path: PathBuf, task: &str) -> Export {
    let mut export = Export {
      path,
      steps: Vec::new(),
      calls: 0,
      prompt: 0,
      completion: 0,
      cached: 0,
    };
    export.say("system", "You are the fake agent. Follow the script.");
    export.say("user", task);
    export
  }

  /// A step that is not a call of the model.
  fn say(&mut self, source: &str, message: &str) {
    self.steps.push(json!({
      "step_id": self.steps.len() + 1,
      "timestamp": jiff::Timestamp::now().to_string(),
      "source": source,
      "message": message,
    }));
  }

  /// One call of the model, which answers with one tool call. Every call
  /// sends the conversation so far, so the input grows, and from the second
  /// call on most of it comes from the cache.
  fn call(&mut self, message: &str) {
    self.calls += 1;
    let prompt = 12_000 + 1_500 * self.calls;
    let cached = if self.calls > 1 { 10_000 } else { 0 };
    let completion = 400;
    self.prompt += prompt;
    self.cached += cached;
    self.completion += completion;
    self.steps.push(json!({
      "step_id": self.steps.len() + 1,
      "timestamp": jiff::Timestamp::now().to_string(),
      "source": "agent",
      "message": message,
      "model_name": MODEL,
      "reasoning_effort": "high",
      "tool_calls": [{
        "tool_call_id": format!("call-{}", self.calls),
        "function_name": "exec",
        "arguments": {"command": "true"},
      }],
      "metrics": {
        "prompt_tokens": prompt,
        "completion_tokens": completion,
        "cached_tokens": cached,
        "extra": {"cache_creation_input_tokens": prompt - cached},
      },
      "extra": {"committed_acu_cost": 0.02, "generation_model": MODEL},
    }));
  }

  fn write(&self) -> io::Result<()> {
    let all = json!({
      "schema_version": "ATIF-v1.7",
      "session_id": format!("fake-{}", std::process::id()),
      "agent": {
        "name": "fake-agent",
        "version": env!("CARGO_PKG_VERSION"),
        "model_name": MODEL,
        "tool_definitions": [{
          "type": "function",
          "function": {
            "name": "exec",
            "description": "Runs a shell command.",
            "parameters": {"type": "object", "properties": {"command": {"type": "string"}}},
          },
        }],
        "extra": {"backend": "none", "permission_mode": "script"},
      },
      "steps": self.steps,
      "final_metrics": {
        "total_prompt_tokens": self.prompt,
        "total_completion_tokens": self.completion,
        "total_cached_tokens": self.cached,
        "total_steps": self.steps.len(),
      },
    });
    if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
      std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&self.path, serde_json::to_vec_pretty(&all)?)
  }
}

fn parse_options(args: &[String]) -> Result<Options, String> {
  let mut options = Options::default();
  let mut words: Vec<&str> = Vec::new();
  let mut i = 0;
  while i < args.len() {
    let arg = args[i].as_str();
    let mut value = |flag: &str| -> Result<String, String> {
      i += 1;
      args
        .get(i)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value"))
    };
    match arg {
      "--script" => options.script = Some(value("--script")?),
      "--findings" => options.findings = Some(PathBuf::from(value("--findings")?)),
      "--export" => options.export = Some(PathBuf::from(value("--export")?)),
      "--prompt-file" => {
        let file = value("--prompt-file")?;
        let text = std::fs::read_to_string(&file)
          .map_err(|e| format!("cannot read prompt file {file}: {e}"))?;
        options.prompt = Some(text);
      }
      "--" => {
        words.extend(args[i + 1..].iter().map(String::as_str));
        break;
      }
      _ if arg.starts_with("--") => return Err(format!("unknown option {arg}")),
      _ => words.push(arg),
    }
    i += 1;
  }
  if !words.is_empty() {
    options.prompt = Some(words.join(" "));
  }
  Ok(options)
}

/// Why the fake agent is leaving, with its exit code.
struct Quit(i32);
type Flow<T> = Result<T, Quit>;

enum Ev {
  Bytes(Vec<u8>),
  Eof,
  Resize,
  Signal(i32),
}

struct Line {
  plain: String,
  /// The same line with colour sequences, when it has any.
  styled: Option<String>,
}

struct App {
  out: io::Stdout,
  rx: Receiver<Ev>,
  raw: bool,
  cols: u16,
  rows: u16,
  name: String,
  started: Instant,
  history: Vec<Line>,
  input: String,
  pending: Vec<u8>,
  in_paste: bool,
  queued: VecDeque<String>,
  step_label: String,
  /// Whether the terminal answered the cursor-position question.
  cpr: bool,
  deaf: bool,
  keys: bool,
  spin: usize,
  export: Option<Export>,
  /// The findings file, once it is written.
  findings_file: Option<PathBuf>,
  /// The lines typed since then.
  since_findings: Vec<String>,
  forgetful: bool,
}

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

fn clip(text: &str, width: usize) -> String {
  let mut out = String::new();
  let mut used = 0;
  for c in text.chars() {
    let w = c.width().unwrap_or(0);
    if used + w > width {
      break;
    }
    used += w;
    out.push(c);
  }
  out
}

fn hex(bytes: &[u8]) -> String {
  bytes
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect::<Vec<_>>()
    .join(" ")
}

impl App {
  fn start() -> App {
    let (tx, rx) = mpsc::channel();

    let stdin_tx = tx.clone();
    std::thread::spawn(move || {
      let mut stdin = io::stdin().lock();
      let mut buf = [0u8; 4096];
      loop {
        match stdin.read(&mut buf) {
          Ok(0) | Err(_) => {
            let _ = stdin_tx.send(Ev::Eof);
            return;
          }
          Ok(n) => {
            if stdin_tx.send(Ev::Bytes(buf[..n].to_vec())).is_err() {
              return;
            }
          }
        }
      }
    });

    use signal_hook::consts::{SIGHUP, SIGTERM, SIGWINCH};
    if let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGWINCH, SIGTERM, SIGHUP]) {
      std::thread::spawn(move || {
        for signal in signals.forever() {
          let ev = if signal == SIGWINCH {
            Ev::Resize
          } else {
            Ev::Signal(signal)
          };
          if tx.send(ev).is_err() {
            return;
          }
        }
      });
    }

    let raw = crossterm::terminal::enable_raw_mode().is_ok();
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let mut app = App {
      out: io::stdout(),
      rx,
      raw,
      cols: cols.max(20),
      rows: rows.max(6),
      name: std::env::var("KEVIN_AGENT").unwrap_or_else(|_| "fake-agent".to_string()),
      started: Instant::now(),
      history: Vec::new(),
      input: String::new(),
      pending: Vec::new(),
      in_paste: false,
      queued: VecDeque::new(),
      step_label: "starting".to_string(),
      cpr: false,
      deaf: false,
      keys: false,
      spin: 0,
      export: None,
      findings_file: None,
      since_findings: Vec::new(),
      forgetful: false,
    };
    // Alternate screen, bracketed paste on, then ask where the cursor is.
    app.write("\x1b[?1049h\x1b[?2004h");
    app.redraw();
    app.write("\x1b[6n");
    app
  }

  fn restore(&mut self) {
    self.write("\x1b[r\x1b[?2004l\x1b[?25h\x1b[?1049l");
    if self.raw {
      let _ = crossterm::terminal::disable_raw_mode();
    }
  }

  fn write(&mut self, text: &str) {
    let _ = self.out.write_all(text.as_bytes());
    let _ = self.out.flush();
  }

  /// First and last row of the transcript, counted from 1.
  fn region(&self) -> (u16, u16) {
    (2, self.rows.saturating_sub(3).max(2))
  }

  fn status_text(&self) -> String {
    let cpr = if self.cpr {
      "yes"
    } else if self.started.elapsed() > Duration::from_secs(1) {
      "no"
    } else {
      "?"
    };
    format!(
      " fake-agent · {} · {}x{} · step {} · cursor reply {cpr}",
      self.name, self.cols, self.rows, self.step_label
    )
  }

  fn status_seq(&self) -> String {
    let width = self.cols as usize;
    let text = clip(&self.status_text(), width.saturating_sub(2));
    let pad = width.saturating_sub(2).saturating_sub(text.width());
    format!("\x1b[1;1H\x1b[7m{text}{}\x1b[0m", " ".repeat(pad + 2))
  }

  fn prompt_seq(&self) -> String {
    let row = self.rows.saturating_sub(1).max(1);
    let shown = self.input.replace('\n', "⏎");
    let room = (self.cols as usize).saturating_sub(4);
    // Show the end of a long input, where the cursor is.
    let mut tail = String::new();
    let mut used = 0;
    for c in shown.chars().rev() {
      let w = c.width().unwrap_or(0);
      if used + w > room {
        break;
      }
      used += w;
      tail.insert(0, c);
    }
    format!("\x1b[{row};1H\x1b[36m>\x1b[0m {tail}\x1b[K")
  }

  fn draw_status(&mut self) {
    let seq = format!("{}{}", self.status_seq(), self.prompt_seq());
    self.write(&seq);
  }

  fn redraw(&mut self) {
    let (top, bottom) = self.region();
    let width = self.cols as usize;
    let mut seq = String::from("\x1b[r\x1b[2J");
    seq.push_str(&self.status_seq());
    seq.push_str(&format!("\x1b[{top};{bottom}r"));
    let room = (bottom - top + 1) as usize;
    let first = self.history.len().saturating_sub(room);
    let start_row = bottom as usize + 1 - (self.history.len() - first);
    for (i, line) in self.history[first..].iter().enumerate() {
      let text = line
        .styled
        .clone()
        .unwrap_or_else(|| clip(&line.plain, width.saturating_sub(1)));
      seq.push_str(&format!("\x1b[{};1H{text}", start_row + i));
    }
    let rule_row = self.rows.saturating_sub(2).max(1);
    seq.push_str(&format!(
      "\x1b[{rule_row};1H\x1b[2m{}\x1b[0m",
      "─".repeat(width)
    ));
    seq.push_str(&format!(
      "\x1b[{};1H\x1b[2m{}\x1b[0m",
      self.rows,
      clip(" fake-agent · type /exit to quit", width.saturating_sub(1))
    ));
    seq.push_str(&self.prompt_seq());
    self.write(&seq);
  }

  /// Adds one line to the transcript. It is written with a real newline at
  /// the bottom of the scroll region, the way a full-screen CLI scrolls.
  fn emit(&mut self, text: &str) {
    self.emit_line(Line {
      plain: text.to_string(),
      styled: None,
    });
  }

  fn emit_line(&mut self, line: Line) {
    let (_, bottom) = self.region();
    let shown = line
      .styled
      .clone()
      .unwrap_or_else(|| clip(&line.plain, (self.cols as usize).saturating_sub(1)));
    let seq = format!("\x1b[{bottom};1H\r\n{shown}\x1b[0m{}", self.prompt_seq());
    self.history.push(line);
    if self.history.len() > 2000 {
      self.history.drain(..1000);
    }
    self.write(&seq);
  }

  /// The end of a turn: one more call of the model in the export file,
  /// which is written again as a whole.
  fn turn(&mut self, message: &str) {
    let Some(export) = &mut self.export else {
      return;
    };
    export.call(message);
    if let Err(e) = export.write() {
      let path = export.path.display().to_string();
      self.export = None;
      self.emit(&format!("could not write the export file {path}: {e}"));
    }
  }

  /// A line typed at the agent, which it answers with a turn.
  fn typed(&mut self, line: &str) {
    if let Some(export) = &mut self.export {
      export.say("user", line);
    }
    match self.findings_file.clone() {
      Some(path) if asks_for_findings(line, &path) => self.update_findings(&path),
      Some(_) => self.since_findings.push(line.to_string()),
      None => {}
    }
    self.turn("noted");
  }

  /// Adds what was typed since the findings to the findings file.
  fn update_findings(&mut self, path: &Path) {
    if self.forgetful {
      self.emit("forgetful: the findings stay as they are");
      return;
    }
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let kept = old.split(AFTER_FINDINGS).next().unwrap_or_default();
    let mut text = format!("{}\n{AFTER_FINDINGS}\n", kept.trim_end());
    if self.since_findings.is_empty() {
      text.push_str("- Nothing more was asked.\n");
    }
    for line in &self.since_findings {
      text.push_str(&format!("- {line}\n"));
    }
    match std::fs::write(path, text) {
      Ok(()) => self.emit(&format!("updated findings in {}", path.display())),
      Err(e) => self.emit(&format!(
        "could not update findings in {}: {e}",
        path.display()
      )),
    }
  }

  fn resize(&mut self) {
    if let Ok((cols, rows)) = crossterm::terminal::size() {
      self.cols = cols.max(20);
      self.rows = rows.max(6);
    }
    self.redraw();
    self.emit(&format!("reflowed to {} x {}", self.cols, self.rows));
  }

  /// Parses typed bytes. Returns the lines that were submitted with Enter.
  fn on_bytes(&mut self, bytes: &[u8]) -> Flow<Vec<String>> {
    self.pending.extend_from_slice(bytes);
    let buf = std::mem::take(&mut self.pending);
    let mut lines = Vec::new();
    let mut i = 0;
    while i < buf.len() {
      if self.in_paste {
        let rest = &buf[i..];
        if let Some(at) = rest.windows(PASTE_END.len()).position(|w| w == PASTE_END) {
          self
            .input
            .push_str(&String::from_utf8_lossy(&rest[..at]).replace('\r', "\n"));
          self.in_paste = false;
          i += at + PASTE_END.len();
          continue;
        }
        // Keep back a tail that could be the start of the end marker.
        let keep = (1..PASTE_END.len())
          .rev()
          .find(|&k| rest.len() >= k && rest[rest.len() - k..] == PASTE_END[..k])
          .unwrap_or(0);
        self
          .input
          .push_str(&String::from_utf8_lossy(&rest[..rest.len() - keep]).replace('\r', "\n"));
        self.pending = rest[rest.len() - keep..].to_vec();
        return Ok(lines);
      }
      let b = buf[i];
      match b {
        0x1b => {
          let rest = &buf[i..];
          if rest.len() == 1 {
            // Could be the start of a sequence. Wait for the next byte.
            self.pending = rest.to_vec();
            return Ok(lines);
          }
          match rest[1] {
            b'[' => {
              let Some(end) = rest[2..].iter().position(|c| (0x40..=0x7e).contains(c)) else {
                self.pending = rest.to_vec();
                return Ok(lines);
              };
              let seq = &rest[..end + 3];
              if seq == PASTE_START {
                self.in_paste = true;
              } else if seq.ends_with(b"R")
                && seq[2..seq.len() - 1]
                  .iter()
                  .all(|c| c.is_ascii_digit() || *c == b';')
              {
                self.cpr = true;
              }
              i += seq.len();
            }
            b'O' => i += rest.len().min(3),
            _ => i += 2,
          }
        }
        b'\r' | b'\n' => {
          lines.push(std::mem::take(&mut self.input));
          i += 1;
        }
        0x7f | 0x08 => {
          self.input.pop();
          i += 1;
        }
        0x03 if !self.keys && !self.deaf => return Err(Quit(130)),
        0x04 if !self.keys && !self.deaf && self.input.is_empty() => return Err(Quit(0)),
        0x00..=0x1f => i += 1,
        _ => {
          let len = match b {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 1,
          };
          if i + len > buf.len() {
            self.pending = buf[i..].to_vec();
            return Ok(lines);
          }
          self
            .input
            .push_str(&String::from_utf8_lossy(&buf[i..i + len]));
          i += len;
        }
      }
    }
    Ok(lines)
  }

  /// Handles events until `until`. With `want_line`, returns as soon as a
  /// line has been submitted. Other lines are shown in the transcript.
  fn pump(&mut self, until: Option<Instant>, want_line: bool) -> Flow<Option<String>> {
    loop {
      if want_line && let Some(line) = self.queued.pop_front() {
        return Ok(Some(line));
      }
      let ev = match until {
        Some(deadline) => {
          let now = Instant::now();
          if now >= deadline {
            return Ok(None);
          }
          match self.rx.recv_timeout(deadline - now) {
            Ok(ev) => ev,
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            Err(RecvTimeoutError::Disconnected) => return Err(Quit(0)),
          }
        }
        None => self.rx.recv().map_err(|_| Quit(0))?,
      };
      match ev {
        Ev::Bytes(bytes) => {
          if self.keys {
            self.emit(&format!("keys: {}", hex(&bytes)));
          }
          let lines = self.on_bytes(&bytes)?;
          self.draw_status();
          for line in lines {
            if self.keys {
              continue;
            }
            if line.trim() == "/exit" {
              if self.deaf {
                self.emit("deaf: ignoring /exit");
              } else {
                return Err(Quit(0));
              }
            } else if want_line {
              self.queued.push_back(line);
            } else {
              self.emit(&format!("you: {line}"));
              self.typed(&line);
            }
          }
        }
        Ev::Eof => return Err(Quit(0)),
        Ev::Resize => self.resize(),
        Ev::Signal(signal) => {
          if self.deaf {
            self.emit(&format!("deaf: ignoring signal {signal}"));
          } else {
            return Err(Quit(128 + signal));
          }
        }
      }
    }
  }

  fn wait(&mut self, secs: f64) -> Flow<()> {
    self
      .pump(Some(Instant::now() + Duration::from_secs_f64(secs)), false)
      .map(|_| ())
  }

  fn run_steps(&mut self, steps: &[Step], task: &str, findings: Option<PathBuf>) -> Flow<()> {
    // Like a real full-screen program, wait a moment for the terminal's
    // answer to the cursor question before going on.
    let patience = Instant::now() + Duration::from_millis(300);
    while !self.cpr && Instant::now() < patience {
      self.pump(Some(Instant::now() + Duration::from_millis(10)), false)?;
    }
    let total = steps.len();
    let labels: Vec<String> = steps.iter().map(Step::label).collect();
    for (index, step) in steps.iter().enumerate() {
      self.step_label = format!("{}/{} {}", index + 1, total, step.label());
      self.draw_status();
      match step {
        Step::Work(secs) => {
          let end = Instant::now() + Duration::from_secs_f64(*secs);
          let mut count = 0;
          while Instant::now() < end {
            count += 1;
            self.emit(&format!("working on it, line {count}"));
            if count % 4 == 0 {
              self.turn("still working");
            }
            let next = (Instant::now() + Duration::from_millis(500)).min(end);
            self.pump(Some(next), false)?;
          }
        }
        Step::Ask(question) => {
          self.emit(question);
          self.emit(WAITING_MARK);
          let answer = loop {
            if let Some(line) = self.pump(None, true)? {
              break line;
            }
          };
          self.emit(&format!("> {answer}"));
          self.emit("thanks, continuing");
          if let Some(export) = &mut self.export {
            export.say("user", &answer);
          }
        }
        Step::Finish => {
          let path = findings
            .clone()
            .or_else(|| {
              std::env::var_os("KEVIN_FINDINGS")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
            })
            .unwrap_or_else(|| PathBuf::from("fake-agent-findings.md"));
          let text = format!(
            "Fake agent {} finished its script.\n\n## What I found\n- Task: {}\n- Steps run: {}\n\n## What I changed\n- Nothing. This is the fake agent.\n\n## Open questions\n- None.\n",
            self.name,
            task_headline(task),
            labels.join(", ")
          );
          if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(dir);
          }
          self.findings_file = Some(path.clone());
          self.since_findings.clear();
          match std::fs::write(&path, text) {
            Ok(()) => self.emit(&format!("wrote findings to {}", path.display())),
            Err(e) => self.emit(&format!(
              "could not write findings to {}: {e}",
              path.display()
            )),
          }
          self.emit("summary: all steps done");
        }
        Step::Crash(code) => return Err(Quit(*code)),
        Step::Heavy(secs) => {
          let child = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
              .args(["--burn", &secs.to_string()])
              .stdin(std::process::Stdio::null())
              .stdout(std::process::Stdio::null())
              .stderr(std::process::Stdio::null())
              .spawn()
          });
          match child {
            Ok(mut child) => {
              self.emit(&format!(
                "heavy: child pid {} is burning CPU and memory for {secs} s",
                child.id()
              ));
              let result = self.wait(*secs);
              let _ = child.kill();
              let _ = child.wait();
              result?;
              self.emit("heavy: child finished");
            }
            Err(e) => self.emit(&format!("heavy: could not start the child: {e}")),
          }
        }
        Step::Spinner(secs) => {
          let end = Instant::now() + Duration::from_secs_f64(*secs);
          while Instant::now() < end {
            self.spin += 1;
            let glyph = ['|', '/', '-', '\\'][self.spin % 4];
            let seq = format!(
              "\x1b[1;{}H\x1b[7m{glyph}\x1b[0m{}",
              self.cols,
              self.prompt_seq()
            );
            self.write(&seq);
            let next = (Instant::now() + Duration::from_millis(100)).min(end);
            self.pump(Some(next), false)?;
          }
        }
        Step::Silent(secs) => self.wait(*secs)?,
        Step::Keys(secs) => {
          self.emit(&format!("keys: showing every byte received for {secs} s"));
          self.keys = true;
          let result = self.wait(*secs);
          self.keys = false;
          self.input.clear();
          result?;
          self.emit("keys: done");
        }
        Step::Paint => self.paint(),
        Step::Detach(secs) => {
          let child = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
              .args(["--nap", &secs.to_string()])
              .stdin(std::process::Stdio::null())
              .stdout(std::process::Stdio::null())
              .stderr(std::process::Stdio::null())
              .spawn()
          });
          match child {
            Ok(child) => self.emit(&format!(
              "detached child pid {} sleeps {secs} s in its own session",
              child.id()
            )),
            Err(e) => self.emit(&format!("detach: could not start the child: {e}")),
          }
        }
        Step::Deaf => {
          self.deaf = true;
          self.emit("deaf: ignoring /exit, SIGTERM and SIGHUP from now on");
        }
        Step::Forgetful => {
          self.forgetful = true;
          self.emit("forgetful: the findings file is left alone from now on");
        }
      }
      self.turn(&format!("finished {}", labels[index]));
    }
    Ok(())
  }

  fn paint(&mut self) {
    let mut colours = String::from("paint: 16 colours ");
    for i in 0..16 {
      colours.push_str(&format!("\x1b[48;5;{i}m  "));
    }
    self.emit_line(Line {
      plain: format!("paint: 16 colours {}", "  ".repeat(16)),
      styled: Some(colours),
    });

    let mut ramp = String::from("paint: 256 ramp ");
    let mut cells = 0;
    for i in (16..232).step_by(9) {
      ramp.push_str(&format!("\x1b[38;5;{i}m█"));
      cells += 1;
    }
    self.emit_line(Line {
      plain: format!("paint: 256 ramp {}", "█".repeat(cells)),
      styled: Some(ramp),
    });

    let mut rgb = String::from("paint: rgb ");
    for i in 0..24u32 {
      rgb.push_str(&format!("\x1b[38;2;{};{};{}m█", 255 - i * 10, i * 10, 128));
    }
    self.emit_line(Line {
      plain: format!("paint: rgb {}", "█".repeat(24)),
      styled: Some(rgb),
    });

    self.emit_line(Line {
      plain: "paint: bold dim italic underline inverse".to_string(),
      styled: Some(
        "paint: \x1b[1mbold\x1b[0m \x1b[2mdim\x1b[0m \x1b[3mitalic\x1b[0m \x1b[4munderline\x1b[0m \x1b[7minverse\x1b[0m"
          .to_string(),
      ),
    });
    self.emit("paint: wide 日本語 and accents é ü ✓");
  }
}

/// Runs the fake agent. Returns its exit code.
pub fn run(args: &[String]) -> i32 {
  match args.first().map(String::as_str) {
    Some("-h") | Some("--help") => {
      print!("{USAGE}");
      return 0;
    }
    Some("--burn") => return burn(args.get(1)),
    Some("--nap") => return nap(args.get(1)),
    _ => {}
  }
  let options = match parse_options(args) {
    Ok(options) => options,
    Err(e) => {
      eprintln!("fake-agent: {e}");
      return 2;
    }
  };
  // Check an explicit script before touching the terminal.
  if let Some(script) = &options.script
    && let Err(e) = parse_script(script)
  {
    eprintln!("fake-agent: {e}");
    return 2;
  }

  let mut app = App::start();
  let code = match session(&mut app, options) {
    Ok(()) => 0,
    Err(Quit(code)) => code,
  };
  app.restore();
  code
}

fn session(app: &mut App, options: Options) -> Flow<()> {
  let task = match options.prompt {
    Some(task) => task,
    None if options.script.is_some() => String::new(),
    None => {
      app.step_label = "waiting for a task".to_string();
      app.draw_status();
      app.emit("no task given. type or paste one and press enter");
      loop {
        if let Some(line) = app.pump(None, true)? {
          break line;
        }
      }
    }
  };
  if !task.trim().is_empty() {
    app.emit(&format!("task: {}", task_headline(&task)));
  }
  app.export = options.export.map(|path| Export::new(path, &task));
  let script = options
    .script
    .as_deref()
    .or_else(|| script_from_task(&task))
    .unwrap_or(DEFAULT_SCRIPT)
    .to_string();
  let steps = match parse_script(&script) {
    Ok(steps) => steps,
    Err(e) => {
      app.emit(&format!(
        "bad script {script:?}: {e}. running {DEFAULT_SCRIPT} instead"
      ));
      parse_script(DEFAULT_SCRIPT).unwrap_or_default()
    }
  };
  app.run_steps(&steps, &task, options.findings)?;
  app.step_label = "idle".to_string();
  app.draw_status();
  app.emit("script finished. idle at the prompt");
  loop {
    let Some(line) = app.pump(None, true)? else {
      continue;
    };
    app.emit(&format!("you: {line}"));
    // More steps, typed at the prompt.
    let more = line.trim().strip_prefix("script:").map(parse_script);
    match more {
      Some(Ok(steps)) => {
        if let Some(export) = &mut app.export {
          export.say("user", &line);
        }
        app.since_findings.push(line.clone());
        let findings = app.findings_file.clone();
        app.run_steps(&steps, &task, findings)?;
        app.step_label = "idle".to_string();
        app.draw_status();
      }
      Some(Err(e)) => app.emit(&format!("bad script: {e}")),
      None => app.typed(&line),
    }
  }
}

/// The heading over what was done after the findings were written.
const AFTER_FINDINGS: &str = "## After the findings";

/// Whether a typed line asks for the findings file to be brought up to date.
fn asks_for_findings(line: &str, path: &Path) -> bool {
  let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
  let line = line.to_lowercase();
  line.contains("update your findings")
    || name.is_some_and(|name| line.contains(&name.to_lowercase()))
}

fn secs_arg(arg: Option<&String>) -> f64 {
  arg
    .and_then(|a| a.parse::<f64>().ok())
    .filter(|s| s.is_finite() && *s >= 0.0)
    .unwrap_or(1.0)
}

/// The child of the `heavy` step: holds 64 MiB and spins one core.
fn burn(arg: Option<&String>) -> i32 {
  let end = Instant::now() + Duration::from_secs_f64(secs_arg(arg));
  let mut block = vec![0u8; 64 * 1024 * 1024];
  for (i, byte) in block.iter_mut().enumerate().step_by(4096) {
    *byte = i as u8;
  }
  let mut x: u64 = 1;
  while Instant::now() < end {
    for _ in 0..1_000_000 {
      x = x
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    }
    let at = (x as usize) % block.len();
    block[at] = x as u8;
  }
  std::hint::black_box(&block);
  0
}

/// The child of the `detach` step: leaves the agent's session and process
/// group, then sleeps. This is what a build daemon started by an agent does.
fn nap(arg: Option<&String>) -> i32 {
  let _ = rustix::process::setsid();
  std::thread::sleep(Duration::from_secs_f64(secs_arg(arg)));
  0
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn scripts() {
    assert_eq!(
      parse_script("work:3,ask:\"which one, a or b?\",work:0.5,finish").unwrap(),
      vec![
        Step::Work(3.0),
        Step::Ask("which one, a or b?".into()),
        Step::Work(0.5),
        Step::Finish
      ]
    );
    assert_eq!(
      parse_script(" crash:3 , heavy:2,spinner:1,silent:4,keys:5,paint,detach:30,deaf,forgetful ")
        .unwrap(),
      vec![
        Step::Crash(3),
        Step::Heavy(2.0),
        Step::Spinner(1.0),
        Step::Silent(4.0),
        Step::Keys(5.0),
        Step::Paint,
        Step::Detach(30.0),
        Step::Deaf,
        Step::Forgetful
      ]
    );
    assert_eq!(
      parse_script("ask:Which one?").unwrap(),
      vec![Step::Ask("Which one?".into())]
    );
    assert!(parse_script("").is_err());
    assert!(parse_script("work").is_err());
    assert!(parse_script("work:soon").is_err());
    assert!(parse_script("dance:3").is_err());
    assert!(parse_script("ask:\"open").is_err());
    assert_eq!(
      parse_script(DEFAULT_SCRIPT).unwrap(),
      vec![Step::Work(5.0), Step::Finish]
    );
  }

  #[test]
  fn script_and_headline_come_out_of_a_task() {
    let task =
      "You are a background agent.\n\nTask:\n\nTrace the UART timeout.\nscript: work:1,finish\n";
    assert_eq!(script_from_task(task), Some("work:1,finish"));
    assert_eq!(task_headline(task), "Trace the UART timeout.");
    assert_eq!(script_from_task("no script here"), None);
    assert_eq!(task_headline("just this\nand that"), "just this");
    assert_eq!(
      script_from_task("Check the notes. script: work:3,finish"),
      Some("work:3,finish")
    );
    assert_eq!(
      task_headline("Check the notes. script: work:3,finish"),
      "Check the notes."
    );
    assert_eq!(
      task_headline("script: work:1\nThe real task"),
      "The real task"
    );
    assert_eq!(task_headline("script: work:1"), "");
  }

  #[test]
  fn options() {
    let args: Vec<String> = [
      "--script",
      "finish",
      "--findings",
      "/tmp/f.md",
      "--",
      "do",
      "the",
      "--thing",
    ]
    .map(String::from)
    .to_vec();
    let o = parse_options(&args).unwrap();
    assert_eq!(o.script.as_deref(), Some("finish"));
    assert_eq!(o.findings, Some(PathBuf::from("/tmp/f.md")));
    assert_eq!(o.export, None);
    assert_eq!(o.prompt.as_deref(), Some("do the --thing"));
    let with_export = ["--export".to_string(), "/tmp/e.json".to_string()];
    assert_eq!(
      parse_options(&with_export).unwrap().export,
      Some(PathBuf::from("/tmp/e.json"))
    );
    assert!(parse_options(&["--export".to_string()]).is_err());
    assert!(parse_options(&["--print".to_string()]).is_err());
    assert!(parse_options(&["--script".to_string()]).is_err());
  }

  #[test]
  fn the_export_file_is_one_kevin_can_read() {
    let dir = std::env::temp_dir().join(format!("kevin-fake-export-{}", std::process::id()));
    let mut export = Export::new(dir.join("deep/e.json"), "Count the files.");
    export.call("first");
    export.say("user", "and the folders");
    export.call("second");
    export.write().unwrap();
    let usage = crate::manager::usage::parse(&std::fs::read(&export.path).unwrap()).unwrap();
    assert_eq!(usage.model.as_deref(), Some(MODEL));
    assert_eq!(usage.effort.as_deref(), Some("high"));
    assert_eq!(usage.prompt_tokens, 13_500 + 15_000);
    assert_eq!(usage.completion_tokens, 800);
    assert_eq!(usage.cached_tokens, 10_000);
    assert_eq!(usage.acus, Some(0.04));
    assert_eq!((usage.model_calls, usage.tool_calls), (2, 2));
    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn clipping_counts_cells() {
    assert_eq!(clip("hello", 3), "hel");
    assert_eq!(clip("日本語", 4), "日本");
    assert_eq!(hex(&[0x1b, b'[', b'A']), "1b 5b 41");
  }
}
