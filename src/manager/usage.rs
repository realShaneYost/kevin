//! Token counts, read from the agent CLI's export file.
//!
//! Kevin sees an agent's terminal and nothing else, so it cannot count
//! tokens itself. An agent CLI that can write its conversation to a file
//! after each turn is asked to (`[usage] export_args`). The file is in the
//! Agent Trajectory Interchange Format, and says what each model call used.
//!
//! Only the numbers and the model's name are read. The text of the
//! conversation is skipped while parsing: it is never kept, shown or logged.
//!
//! The files are read on a thread of their own. A long conversation makes a
//! large file, and the main loop must not wait for it.
//!
//! When an agent has ended, what it used goes into a ledger as one line of
//! numbers. The totals for the day and the month are added up from that
//! file, so they are still there after kevin has been started again.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manager::Event;

/// How often a file that does not parse is tried again before it is left
/// alone until it changes. A file caught half-written parses the next time.
const TRIES: u8 = 3;

/// What an agent has used so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Usage {
  /// The model of the last model call, or the one the session started with.
  pub model: Option<String>,
  /// The reasoning effort of the last model call, when the file says.
  pub effort: Option<String>,
  /// Tokens sent to the model. Those read from the cache are included.
  pub prompt_tokens: u64,
  /// Tokens the model wrote.
  pub completion_tokens: u64,
  /// The part of `prompt_tokens` that came from the cache.
  pub cached_tokens: u64,
  /// The agent CLI's own cost figure, added up over the model calls. None
  /// when the file has no such figure.
  pub acus: Option<f64>,
  pub model_calls: u64,
  pub tool_calls: u64,
  /// Subagents the agent started itself. What they used is counted in.
  pub subagents: u64,
}

impl Usage {
  /// Tokens in and out together.
  pub fn tokens(&self) -> u64 {
    self.prompt_tokens + self.completion_tokens
  }

  /// True when the model was never called.
  pub fn is_empty(&self) -> bool {
    self.model_calls == 0 && self.tokens() == 0
  }

  /// How much of the input came from the cache, in percent.
  pub fn cached_percent(&self) -> Option<u64> {
    (self.prompt_tokens > 0).then(|| {
      (self.cached_tokens.min(self.prompt_tokens) as f64 * 100.0 / self.prompt_tokens as f64)
        .round() as u64
    })
  }

  /// One line for the log.
  pub fn summary(&self) -> String {
    let mut line = format!(
      "model {}, {} input tokens ({} from the cache), {} output tokens",
      self.model.as_deref().unwrap_or("unknown"),
      self.prompt_tokens,
      self.cached_tokens,
      self.completion_tokens
    );
    if let Some(acus) = self.acus {
      line.push_str(&format!(", {acus:.3} ACUs"));
    }
    line.push_str(&format!(
      ", {} model calls, {} tool calls",
      self.model_calls, self.tool_calls
    ));
    if let Some(effort) = &self.effort {
      line.push_str(&format!(", effort {effort}"));
    }
    if self.subagents > 0 {
      line.push_str(&format!(", {} subagent(s) counted in", self.subagents));
    }
    line
  }
}

// The parts of the file that are read. Everything else is skipped.

#[derive(Deserialize, Default)]
#[serde(default)]
struct Trajectory {
  agent: Option<AgentPart>,
  steps: Option<Vec<Step>>,
  final_metrics: Option<Totals>,
  subagent_trajectories: Option<Vec<Trajectory>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AgentPart {
  model_name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Step {
  model_name: Option<String>,
  /// A word such as "high", or a number.
  reasoning_effort: Option<Value>,
  tool_calls: Option<Vec<IgnoredAny>>,
  metrics: Option<Metrics>,
  extra: Option<StepExtra>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Metrics {
  prompt_tokens: Option<f64>,
  completion_tokens: Option<f64>,
  cached_tokens: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct StepExtra {
  committed_acu_cost: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Totals {
  total_prompt_tokens: Option<f64>,
  total_completion_tokens: Option<f64>,
  total_cached_tokens: Option<f64>,
}

fn whole(value: Option<f64>) -> u64 {
  value
    .filter(|v| v.is_finite() && *v > 0.0)
    .map_or(0, |v| v.round() as u64)
}

impl Trajectory {
  /// Adds what this conversation used, and what its subagents used.
  fn add_to(&self, usage: &mut Usage) {
    let (mut prompt, mut completion, mut cached) = (0, 0, 0);
    for step in self.steps.iter().flatten() {
      if let Some(metrics) = &step.metrics {
        usage.model_calls += 1;
        prompt += whole(metrics.prompt_tokens);
        completion += whole(metrics.completion_tokens);
        cached += whole(metrics.cached_tokens);
      }
      usage.tool_calls += step.tool_calls.as_ref().map_or(0, Vec::len) as u64;
      let cost = step.extra.as_ref().and_then(|e| e.committed_acu_cost);
      if let Some(cost) = cost.filter(|c| c.is_finite() && *c >= 0.0) {
        *usage.acus.get_or_insert(0.0) += cost;
      }
    }
    // The file's own totals count when they are higher: steps may have
    // been left out of the list, and the totals still cover them.
    if let Some(totals) = &self.final_metrics {
      prompt = prompt.max(whole(totals.total_prompt_tokens));
      completion = completion.max(whole(totals.total_completion_tokens));
      cached = cached.max(whole(totals.total_cached_tokens));
    }
    usage.prompt_tokens += prompt;
    usage.completion_tokens += completion;
    usage.cached_tokens += cached;
    for sub in self.subagent_trajectories.iter().flatten() {
      usage.subagents += 1;
      sub.add_to(usage);
    }
  }
}

/// Reads the usage out of an export file's bytes.
pub fn parse(bytes: &[u8]) -> Result<Usage, String> {
  let root: Trajectory = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
  let Some(steps) = &root.steps else {
    return Err("the file has no list of steps".to_string());
  };
  let named = |name: &Option<String>| name.clone().filter(|n| !n.trim().is_empty());
  let mut usage = Usage {
    model: steps
      .iter()
      .rev()
      .find_map(|step| named(&step.model_name))
      .or_else(|| root.agent.as_ref().and_then(|a| named(&a.model_name))),
    effort: steps
      .iter()
      .rev()
      .find_map(|step| match &step.reasoning_effort {
        Some(Value::String(word)) if !word.trim().is_empty() => Some(word.clone()),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
      }),
    ..Usage::default()
  };
  root.add_to(&mut usage);
  Ok(usage)
}

/// What a number of agents used, added up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Sum {
  /// None when none of them had a cost figure.
  pub acus: Option<f64>,
  pub tokens: u64,
  pub agents: u64,
}

impl Sum {
  fn add(&mut self, acus: Option<f64>, tokens: u64) {
    if let Some(acus) = acus {
      self.acus = Some(self.acus.unwrap_or(0.0) + acus);
    }
    self.tokens += tokens;
    self.agents += 1;
  }
}

/// What kevin's agents used today and in this month.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Spent {
  /// The day `today` is for, as `YYYY-MM-DD`.
  pub day: String,
  pub today: Sum,
  pub month: Sum,
}

/// The `YYYY-MM` of a day.
fn month_of(day: &str) -> &str {
  day.get(..7).unwrap_or(day)
}

impl Spent {
  /// Adds up the ledger's lines for a day and for its month. A ledger that
  /// is not there yet is an empty one.
  pub fn load(ledger: &Path, day: &str) -> Spent {
    let mut spent = Spent {
      day: day.to_string(),
      ..Spent::default()
    };
    let text = std::fs::read_to_string(ledger).unwrap_or_default();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
      let Ok(record) = serde_json::from_str::<Record>(line) else {
        continue;
      };
      let tokens = record.input_tokens + record.output_tokens;
      if record.day == day {
        spent.today.add(record.acus, tokens);
      }
      if month_of(&record.day) == month_of(day) {
        spent.month.add(record.acus, tokens);
      }
    }
    spent
  }

  /// Counts one more agent in.
  pub fn add(&mut self, usage: &Usage) {
    self.today.add(usage.acus, usage.tokens());
    self.month.add(usage.acus, usage.tokens());
  }

  /// A new day starts at nothing, and so does a new month.
  pub fn roll(&mut self, day: &str) {
    if self.day == day {
      return;
    }
    if month_of(&self.day) != month_of(day) {
      self.month = Sum::default();
    }
    self.today = Sum::default();
    self.day = day.to_string();
  }
}

/// One line of the ledger: what an agent that has ended used. Numbers and
/// names only.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Record {
  day: String,
  agent: String,
  model: Option<String>,
  acus: Option<f64>,
  input_tokens: u64,
  cached_tokens: u64,
  output_tokens: u64,
  model_calls: u64,
}

/// Adds an agent's line to the ledger.
fn record(ledger: &Path, day: &str, agent: &str, usage: &Usage) -> std::io::Result<()> {
  let record = Record {
    day: day.to_string(),
    agent: agent.to_string(),
    model: usage.model.clone(),
    acus: usage.acus,
    input_tokens: usage.prompt_tokens,
    cached_tokens: usage.cached_tokens,
    output_tokens: usage.completion_tokens,
    model_calls: usage.model_calls,
  };
  let mut line = serde_json::to_string(&record)?;
  line.push('\n');
  let mut file = OpenOptions::new()
    .append(true)
    .create(true)
    .mode(0o600)
    .open(ledger)?;
  // One write, so that two managers never mix their lines.
  file.write_all(line.as_bytes())
}

/// One agent's export file.
#[derive(Debug, Clone)]
pub struct Watch {
  pub id: u64,
  pub name: String,
  pub file: PathBuf,
}

enum Message {
  Watch(Watch),
  /// The agent has ended: read its file one last time.
  Finish(u64),
}

/// A file's time of change and length. A different pair means a new read.
type Stamp = (SystemTime, u64);

fn stamp(file: &Path) -> Option<Stamp> {
  let meta = std::fs::metadata(file).ok()?;
  Some((meta.modified().ok()?, meta.len()))
}

struct Entry {
  watch: Watch,
  /// The file as it was when it was last read, or given up on.
  seen: Option<Stamp>,
  /// How often the file as it is now has failed to parse.
  failed: Option<(Stamp, u8)>,
  latest: Option<Usage>,
}

impl Entry {
  /// Reads the file when it has changed. Returns true when there are new
  /// figures. `last` says that the file is not going to change again.
  fn read(&mut self, last: bool) -> bool {
    let Some(now) = stamp(&self.watch.file) else {
      return false;
    };
    if self.seen == Some(now) {
      return false;
    }
    let parsed = std::fs::read(&self.watch.file)
      .map_err(|e| e.to_string())
      .and_then(|bytes| parse(&bytes));
    match parsed {
      Ok(usage) => {
        self.seen = Some(now);
        self.failed = None;
        let changed = self.latest.as_ref() != Some(&usage);
        self.latest = Some(usage);
        changed
      }
      Err(problem) => {
        let tries = match self.failed {
          Some((at, tries)) if at == now => tries + 1,
          _ => 1,
        };
        self.failed = Some((now, tries));
        if last || tries >= TRIES {
          self.seen = Some(now);
          log::warn!(
            "agent {}: the export file {} cannot be read for token counts: {problem}",
            self.watch.name,
            self.watch.file.display()
          );
        }
        false
      }
    }
  }

  /// The last read of an agent that has ended. What it used goes into the
  /// ledger.
  fn finish(mut self, events: &Sender<Event>, files: &Files) {
    self.read(true);
    if let Some(usage) = self.latest {
      log::info!("agent {} used: {}", self.watch.name, usage.summary());
      if let Some(ledger) = files.ledger.as_deref().filter(|_| !usage.is_empty())
        && let Err(e) = record(ledger, &crate::paths::today(), &self.watch.name, &usage)
      {
        log::warn!("cannot write to {}: {e}", ledger.display());
      }
      let _ = events.send(Event::Usage(self.watch.id, usage, true));
    }
    if !files.keep {
      let _ = std::fs::remove_file(&self.watch.file);
    }
  }
}

/// What the thread does with files.
#[derive(Debug, Clone, Default)]
pub struct Files {
  /// Keep each export file after its agent has ended.
  pub keep: bool,
  /// Where the line of an agent that has ended goes. None: nowhere.
  pub ledger: Option<PathBuf>,
}

/// The thread that reads the export files.
pub struct Reader {
  messages: Option<Sender<Message>>,
  thread: Option<JoinHandle<()>>,
}

impl Reader {
  /// Starts the thread. The files are looked at every `every`, and read
  /// when they have changed.
  pub fn start(events: Sender<Event>, every: Duration, files: Files) -> Reader {
    let (messages, inbox) = mpsc::channel::<Message>();
    let thread = std::thread::spawn(move || {
      let mut entries: Vec<Entry> = Vec::new();
      let mut due = Instant::now() + every;
      loop {
        // With nothing to watch the thread sleeps until it is told of a file.
        let message = if entries.is_empty() {
          inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
          inbox.recv_timeout(due.saturating_duration_since(Instant::now()))
        };
        match message {
          Ok(Message::Watch(watch)) => {
            if entries.is_empty() {
              due = Instant::now() + every;
            }
            entries.push(Entry {
              watch,
              seen: None,
              failed: None,
              latest: None,
            });
          }
          Ok(Message::Finish(id)) => {
            if let Some(at) = entries.iter().position(|e| e.watch.id == id) {
              entries.remove(at).finish(&events, &files);
            }
          }
          Err(RecvTimeoutError::Timeout) => {
            due = Instant::now() + every;
            for entry in &mut entries {
              if entry.read(false)
                && let Some(usage) = &entry.latest
              {
                let _ = events.send(Event::Usage(entry.watch.id, usage.clone(), false));
              }
            }
          }
          // The manager is stopping. Whatever is still watched has ended with it.
          Err(RecvTimeoutError::Disconnected) => {
            for entry in entries {
              entry.finish(&events, &files);
            }
            return;
          }
        }
      }
    });
    Reader {
      messages: Some(messages),
      thread: Some(thread),
    }
  }

  fn send(&self, message: Message) {
    if let Some(messages) = &self.messages {
      let _ = messages.send(message);
    }
  }

  /// From now on this agent's file is read whenever it changes.
  pub fn watch(&self, watch: Watch) {
    self.send(Message::Watch(watch));
  }

  /// The agent has ended. Its file is read one last time and then removed.
  pub fn finish(&self, id: u64) {
    self.send(Message::Finish(id));
  }
}

impl Drop for Reader {
  /// Lets the thread finish the files it still has, so that none is left
  /// behind when the manager stops.
  fn drop(&mut self) {
    self.messages = None;
    if let Some(thread) = self.thread.take() {
      let _ = thread.join();
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The shape of a real export file, with the conversation left out.
  const SAMPLE: &str = r#"{
    "schema_version": "ATIF-v1.7",
    "session_id": "s-1",
    "agent": {
      "name": "some-cli",
      "version": "1.2.3",
      "model_name": "model-a",
      "tool_definitions": [{"type": "function", "function": {"name": "exec", "parameters": {}}}],
      "extra": {"backend": "b", "permission_mode": "p"}
    },
    "steps": [
      {"step_id": 1, "timestamp": "2026-12-29T10:00:00+00:00", "source": "system",
       "message": "rules", "extra": {"telemetry": {"source": "system", "operation": "unknown"}}},
      {"step_id": 2, "source": "user", "message": "the task"},
      {"step_id": 3, "source": "agent", "message": "looking", "model_name": "model-a",
       "tool_calls": [{"tool_call_id": "1", "function_name": "exec", "arguments": {}}, {"tool_call_id": "2"}],
       "metrics": {"prompt_tokens": 12000, "completion_tokens": 300,
                   "extra": {"cache_creation_input_tokens": 11000}},
       "extra": {"committed_acu_cost": 0.25, "generation_model": "model-a"}},
      {"step_id": 4, "source": "agent", "message": "done", "model_name": "model-b",
       "reasoning_effort": "high", "tool_calls": [],
       "metrics": {"prompt_tokens": 14000, "completion_tokens": 700, "cached_tokens": 11000},
       "extra": {"committed_acu_cost": 0.5}}
    ],
    "final_metrics": {"total_prompt_tokens": 26000, "total_completion_tokens": 1000,
                      "total_cached_tokens": 11000, "total_steps": 4}
  }"#;

  #[test]
  fn reads_the_numbers_and_the_model() {
    let usage = parse(SAMPLE.as_bytes()).unwrap();
    assert_eq!(
      usage,
      Usage {
        model: Some("model-b".to_string()),
        effort: Some("high".to_string()),
        prompt_tokens: 26000,
        completion_tokens: 1000,
        cached_tokens: 11000,
        acus: Some(0.75),
        model_calls: 2,
        tool_calls: 2,
        subagents: 0,
      }
    );
    assert_eq!(usage.tokens(), 27000);
    assert_eq!(usage.cached_percent(), Some(42));
    assert_eq!(
      usage.summary(),
      "model model-b, 26000 input tokens (11000 from the cache), 1000 output tokens, \
       0.750 ACUs, 2 model calls, 2 tool calls, effort high"
    );
  }

  #[test]
  fn a_session_that_has_not_called_the_model_yet() {
    let text = r#"{"schema_version": "ATIF-v1.7", "agent": {"name": "x", "version": "1", "model_name": "model-a"},
      "steps": [{"step_id": 1, "source": "user", "message": "hello"}],
      "final_metrics": {"total_prompt_tokens": 0, "total_completion_tokens": 0, "total_cached_tokens": 0, "total_steps": 0}}"#;
    let usage = parse(text.as_bytes()).unwrap();
    assert_eq!(usage.model.as_deref(), Some("model-a"));
    assert_eq!(usage.tokens(), 0);
    assert_eq!(usage.acus, None);
    assert_eq!(usage.cached_percent(), None);
    assert_eq!(usage.effort, None);
  }

  #[test]
  fn the_totals_count_when_steps_are_missing() {
    let text = r#"{"steps": [
        {"source": "agent", "message": "", "metrics": {"prompt_tokens": 100, "completion_tokens": 10}}
      ],
      "final_metrics": {"total_prompt_tokens": 900, "total_completion_tokens": 5, "total_cached_tokens": 700}}"#;
    let usage = parse(text.as_bytes()).unwrap();
    assert_eq!(usage.prompt_tokens, 900);
    assert_eq!(usage.completion_tokens, 10);
    assert_eq!(usage.cached_tokens, 700);
    assert_eq!(usage.model, None);
  }

  #[test]
  fn subagents_are_counted_in() {
    let text = r#"{"steps": [
        {"source": "agent", "message": "", "metrics": {"prompt_tokens": 100, "completion_tokens": 10},
         "extra": {"committed_acu_cost": 1.0}}
      ],
      "subagent_trajectories": [
        {"trajectory_id": "a", "agent": {"name": "x", "version": "1", "model_name": "small"},
         "steps": [{"source": "agent", "message": "", "model_name": "small",
                    "tool_calls": [{}],
                    "metrics": {"prompt_tokens": 40, "completion_tokens": 4, "cached_tokens": 30},
                    "extra": {"committed_acu_cost": 0.5}}],
         "subagent_trajectories": [
           {"trajectory_id": "b", "steps": [{"source": "agent", "message": "",
            "metrics": {"prompt_tokens": 7, "completion_tokens": 1}}]}
         ]}
      ]}"#;
    let usage = parse(text.as_bytes()).unwrap();
    assert_eq!(usage.prompt_tokens, 147);
    assert_eq!(usage.completion_tokens, 15);
    assert_eq!(usage.cached_tokens, 30);
    assert_eq!(usage.acus, Some(1.5));
    assert_eq!(
      (usage.model_calls, usage.tool_calls, usage.subagents),
      (3, 1, 2)
    );
    // The model is the agent's own, not a subagent's.
    assert_eq!(usage.model, None);
  }

  #[test]
  fn odd_values_do_not_break_the_read() {
    let text = r#"{"agent": null, "steps": [
        {"source": "agent", "message": ["parts"], "model_name": null, "reasoning_effort": 0.5,
         "tool_calls": null, "metrics": {"prompt_tokens": 12.0, "completion_tokens": null, "cached_tokens": -4},
         "extra": {"committed_acu_cost": null}},
        {"source": "system", "message": "", "metrics": null, "extra": null}
      ], "final_metrics": null, "subagent_trajectories": null}"#;
    let usage = parse(text.as_bytes()).unwrap();
    assert_eq!(usage.prompt_tokens, 12);
    assert_eq!(usage.cached_tokens, 0);
    assert_eq!(usage.effort.as_deref(), Some("0.5"));
    assert_eq!(usage.model_calls, 1);
    assert_eq!(usage.acus, None);
  }

  #[test]
  fn other_files_are_refused() {
    assert!(parse(b"").is_err());
    assert!(parse(b"{\"steps\": [").is_err());
    assert!(parse(b"[1, 2]").is_err());
    assert_eq!(
      parse(b"{\"hello\": 1}").unwrap_err(),
      "the file has no list of steps"
    );
    assert!(parse(b"{\"steps\": [{\"metrics\": \"none\"}]}").is_err());
  }

  #[test]
  fn the_thread_reads_a_file_as_it_changes_and_removes_it_at_the_end() {
    let dir = std::env::temp_dir().join(format!("kevin-usage-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("one.json");
    let ledger = dir.join("spent.jsonl");
    let files = Files {
      keep: false,
      ledger: Some(ledger.clone()),
    };
    let (events, inbox) = mpsc::channel();
    let reader = Reader::start(events, Duration::from_millis(20), files);
    reader.watch(Watch {
      id: 7,
      name: "one".to_string(),
      file: file.clone(),
    });
    let next = |inbox: &mpsc::Receiver<Event>| match inbox.recv_timeout(Duration::from_secs(10)) {
      Ok(Event::Usage(id, usage, last)) => (id, usage, last),
      _ => panic!("no usage arrived"),
    };

    // Half a file is not an answer. The whole file is.
    std::fs::write(&file, &SAMPLE[..200]).unwrap();
    std::thread::sleep(Duration::from_millis(80));
    assert!(inbox.try_recv().is_err());
    std::fs::write(&file, SAMPLE).unwrap();
    let (id, usage, last) = next(&inbox);
    assert_eq!((id, usage.prompt_tokens, last), (7, 26000, false));
    assert!(!ledger.exists(), "nothing is written down while it runs");

    // The same figures again are not sent again.
    std::fs::write(&file, format!("{SAMPLE}\n")).unwrap();
    std::thread::sleep(Duration::from_millis(80));
    assert!(inbox.try_recv().is_err());

    // The end: the last figures once more, and the file is gone.
    reader.finish(7);
    let (id, usage, last) = next(&inbox);
    assert_eq!((id, usage.completion_tokens, last), (7, 1000, true));
    drop(reader);
    assert!(!file.exists());

    // Its line is in the ledger, and counts for today and this month.
    let today = crate::paths::today();
    let spent = Spent::load(&ledger, &today);
    let sum = Sum {
      acus: usage.acus,
      tokens: 27000,
      agents: 1,
    };
    assert_eq!((spent.today, spent.month), (sum, sum));
    let line = std::fs::read_to_string(&ledger).unwrap();
    assert!(
      line.contains("\"agent\":\"one\"") && line.ends_with('\n'),
      "{line}"
    );
    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn the_ledger_is_added_up_by_day_and_month() {
    let dir = std::env::temp_dir().join(format!("kevin-ledger-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ledger = dir.join("spent.jsonl");
    assert_eq!(
      Spent::load(&ledger, "2026-12-29").today,
      Sum::default(),
      "no ledger yet"
    );

    let used = |acus: Option<f64>, input: u64| Usage {
      acus,
      prompt_tokens: input,
      completion_tokens: 100,
      model_calls: 1,
      ..Usage::default()
    };
    record(&ledger, "2026-11-30", "old", &used(Some(9.0), 900)).unwrap();
    record(&ledger, "2026-12-01", "first", &used(Some(1.5), 1900)).unwrap();
    record(&ledger, "2026-12-29", "a", &used(Some(0.25), 400)).unwrap();
    record(&ledger, "2026-12-29", "b", &used(None, 900)).unwrap();
    // A line that is not a record is passed over.
    let mut text = std::fs::read_to_string(&ledger).unwrap();
    text.push_str("not json\n\n");
    std::fs::write(&ledger, text).unwrap();

    let mut spent = Spent::load(&ledger, "2026-12-29");
    let today = Sum {
      acus: Some(0.25),
      tokens: 1500,
      agents: 2,
    };
    let month = Sum {
      acus: Some(1.75),
      tokens: 3500,
      agents: 3,
    };
    assert_eq!((spent.today, spent.month), (today, month));

    // The next day starts at nothing. The month goes on.
    spent.roll("2026-12-30");
    assert_eq!((spent.today, spent.month), (Sum::default(), month));
    spent.add(&used(Some(1.0), 0));
    assert_eq!(spent.today.acus, Some(1.0));
    assert_eq!(spent.month.acus, Some(2.75));
    // So does the next month.
    spent.roll("2027-01-01");
    assert_eq!((spent.today, spent.month), (Sum::default(), Sum::default()));
    assert_eq!(spent.day, "2027-01-01");

    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&ledger).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn files_still_watched_are_finished_when_the_manager_stops() {
    let dir = std::env::temp_dir().join(format!("kevin-usage-stop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (kept, removed) = (dir.join("kept.json"), dir.join("removed.json"));
    for (file, keep) in [(&kept, true), (&removed, false)] {
      std::fs::write(file, SAMPLE).unwrap();
      let (events, inbox) = mpsc::channel();
      let files = Files { keep, ledger: None };
      let reader = Reader::start(events, Duration::from_secs(3600), files);
      reader.watch(Watch {
        id: 1,
        name: "one".to_string(),
        file: file.clone(),
      });
      drop(reader);
      assert!(matches!(inbox.try_recv(), Ok(Event::Usage(1, _, true))));
    }
    assert!(kept.exists());
    assert!(!removed.exists());
    let _ = std::fs::remove_dir_all(&dir);
  }
}
