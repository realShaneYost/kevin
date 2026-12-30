//! The manager: the long-running process that owns every agent.
//!
//! One main loop on the main thread owns all program state. Helper threads
//! (terminal input, one reader and one writer per agent, the socket, signals)
//! only hand it events. See docs/PLAN.md section 3.

pub mod agent;
pub mod findings;
pub mod procs;
pub mod pty;
pub mod registry;
pub mod sampler;
pub mod screen;
pub mod status;
pub mod telemetry;
pub mod usage;

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::{self, EXPORT_FILE_SLOT, Loaded, TaskDelivery};
use crate::error::{Context, Result};
use crate::ipc::{self, AgentInfo, Op, Request};
use crate::manager::agent::{Agent, Closing, CommandLine, Start, TickCtx};
use crate::manager::procs::{Procs, TagScan};
use crate::manager::registry::Registry;
use crate::manager::sampler::{Sampler, Watch};
use crate::manager::status::{Patterns, State, Timing};
use crate::{paths, tui};

/// The size agents get when there is no terminal to measure.
pub const HEADLESS_SIZE: (u16, u16) = (120, 40);
/// At most this many frames a second.
const FRAME: Duration = Duration::from_millis(33);
/// The tick while shutting down, so the exit is prompt.
const SHUTDOWN_TICK: Duration = Duration::from_millis(100);
/// D4: on a signal, each step of the close sequence gets this long.
const SIGNAL_STEP: Duration = Duration::from_secs(2);
/// C6: other agents are resized once the pane size has held this long.
const RESIZE_SETTLE: Duration = Duration::from_millis(500);
/// How many Screen lines `result` returns for an unfinished agent.
const TAIL_LINES: usize = 15;
/// How often the date is looked at, for the day's totals.
const DATE_CHECK: Duration = Duration::from_secs(20);

/// What the helper threads hand to the main loop.
pub enum Event {
  /// A key, a paste or a resize from the terminal.
  Term(crossterm::event::Event),
  /// An agent has output waiting. The flag is cleared before reading.
  PtyData(u64, Arc<AtomicBool>),
  /// An agent's terminal was closed by everything that had it open.
  PtyEof(u64),
  /// A socket request and where its reply goes.
  Ipc(Request, Sender<Value>),
  /// `SIGTERM`, `SIGHUP` or `SIGINT`.
  Signal(i32),
  /// CPU and memory figures from the sampler thread.
  Sample(sampler::Sample),
  /// What an agent has used so far, from the thread that reads the export
  /// files. The flag is true for the last figures of an agent that has ended.
  Usage(u64, usage::Usage, bool),
}

pub struct Options {
  pub headless: bool,
  /// `--size`, as (cols, rows).
  pub size: Option<(u16, u16)>,
}

/// What the manager knows about the MCP shim (plan D9).
#[derive(Debug, Default, Clone)]
pub struct Shim {
  /// When the last `hello` arrived. Cleared by `bye`.
  pub since: Option<Duration>,
  /// Requests that came through the shim since the manager started.
  pub calls: u64,
}

struct Shutdown {
  /// Use these in place of the configured close timeouts.
  step: Option<Duration>,
  /// After this, whatever is left is killed.
  hard_deadline: Duration,
}

pub struct Manager {
  pub loaded: Loaded,
  pub registry: Registry,
  pub shim: Shim,
  /// The newest findings files, for the dashboard.
  pub findings: Vec<findings::Item>,
  pub patterns: Patterns,
  /// The whole machine's CPU and memory at the last sample.
  pub machine: Option<sampler::Machine>,
  findings_signature: u64,
  procs: Option<Procs>,
  sampler: Sampler,
  /// Reads the agents' export files. None when token counts are off.
  usage: Option<usage::Reader>,
  /// What the agents that have ended used today and this month.
  spent: usage::Spent,
  /// When the date was last looked at.
  spent_checked: Duration,
  started: Instant,
  helper: PathBuf,
  events: Sender<Event>,
  /// (rows, cols) for agent terminals.
  agent_size: (u16, u16),
  pending_resize: Option<Duration>,
  shutdown: Option<Shutdown>,
}

impl Manager {
  pub fn new(loaded: Loaded, events: Sender<Event>, agent_size: (u16, u16)) -> Result<Manager> {
    let status = &loaded.config.status;
    let patterns = Patterns::new(&status.waiting_patterns, status.waiting_scan_lines)
      .map_err(crate::error::Error::msg)?;
    let helper = std::env::current_exe().context("cannot find kevin's own program file")?;
    let findings_dir = loaded.findings_dir();
    std::fs::create_dir_all(&findings_dir).context(format!(
      "cannot create the findings directory {}",
      findings_dir.display()
    ))?;
    paths::ensure_private_dir(&paths::tasks_dir()).context("cannot create the tasks directory")?;
    if loaded.config.debug.record_pty {
      paths::ensure_private_dir(&paths::pty_record_dir())
        .context("cannot create the recording directory")?;
    }
    let every = config::secs(loaded.config.status.sample_secs);
    let sampler = Sampler::start(events.clone(), every);
    let usage = if loaded.config.usage.export_args.is_empty() {
      None
    } else {
      // The export files hold whole conversations.
      paths::ensure_private_dir(&paths::usage_dir())
        .context("cannot create the directory for export files")?;
      let files = usage::Files {
        keep: loaded.config.usage.keep_files,
        ledger: Some(paths::spent_file()),
      };
      Some(usage::Reader::start(events.clone(), every, files))
    };
    let spent = match &usage {
      Some(_) => usage::Spent::load(&paths::spent_file(), &paths::today()),
      None => usage::Spent::default(),
    };
    // TODO(v2): a detached daemon that outlives the TUI would be started here.
    Ok(Manager {
      loaded,
      registry: Registry::default(),
      shim: Shim::default(),
      findings: Vec::new(),
      patterns,
      machine: None,
      findings_signature: 0,
      procs: Procs::new(),
      sampler,
      usage,
      spent,
      spent_checked: Duration::ZERO,
      started: Instant::now(),
      helper,
      events,
      agent_size,
      pending_resize: None,
      shutdown: None,
    })
  }

  /// Which config the manager runs on, for error messages. The usual cause
  /// of a wrong `agent_cmd` is a manager started without its config file.
  pub fn config_hint(&self) -> String {
    match &self.loaded.source {
      Some(path) => format!("The manager's config file is {}", paths::display_tilde(path)),
      None => "The manager found no config file and is using the built-in defaults. Restart it with --config <file>".to_string(),
    }
  }

  /// What is wrong with the setup, if agents could not be started right now.
  pub fn startup_problem(&self) -> Option<String> {
    let problem = resolve_agent_cmd(&self.loaded, &self.helper).err()?;
    Some(format!(
      "Agents cannot start: {problem}. {}.",
      self.config_hint()
    ))
  }

  /// The manager's clock: time since it started.
  pub fn now(&self) -> Duration {
    self.started.elapsed()
  }

  pub fn shutting_down(&self) -> bool {
    self.shutdown.is_some()
  }

  /// True when shutting down and nothing of any agent is left.
  pub fn finished(&self) -> bool {
    self.shutdown.is_some() && self.registry.agents.iter().all(Agent::gone)
  }

  fn tick_ctx(&self) -> (Timing, Duration, Duration, Duration, Duration, Duration) {
    let c = &self.loaded.config;
    let step = self.shutdown.as_ref().and_then(|s| s.step);
    (
      Timing {
        quiet_after: config::secs(c.status.quiet_after_secs),
        waiting_after: config::secs(c.status.waiting_after_secs),
      },
      config::secs(c.status.done_grace_secs),
      config::secs(c.close.wrap_up_timeout_secs),
      step.unwrap_or(config::secs(c.close.exit_timeout_secs)),
      step.unwrap_or(config::secs(c.close.term_timeout_secs)),
      config::secs(c.task.type_after_quiet_secs.unwrap_or(1.0)),
    )
  }

  pub fn tick_interval(&self) -> Duration {
    if self.shutdown.is_some() {
      SHUTDOWN_TICK
    } else {
      config::secs(self.loaded.config.status.tick_secs).max(Duration::from_millis(20))
    }
  }

  /// Everything that depends on time.
  pub fn tick(&mut self) {
    let now = self.now();
    let (timing, done_grace, wrap_up_timeout, exit_timeout, term_timeout, type_after_quiet) =
      self.tick_ctx();
    let ctx = TickCtx {
      timing,
      patterns: &self.patterns,
      done_grace,
      // While shutting down, agents are closed by the shutdown itself.
      auto_close: self.loaded.config.close.auto_close,
      exit_input: &self.loaded.config.close.exit_input,
      wrap_up_timeout,
      exit_timeout,
      term_timeout,
      type_after_quiet,
    };
    let mut scan = TagScan::new(&mut self.procs);
    for agent in &mut self.registry.agents {
      agent.tick(now, &ctx, &mut scan);
    }

    // The sampler measures the agents whose process is running.
    let running = self.registry.agents.iter().filter(|a| a.alive());
    self.sampler.watch(
      running
        .filter_map(|a| {
          Some(Watch {
            id: a.id,
            pid: a.pid?,
          })
        })
        .collect(),
    );

    self.finish_usage();
    // A new day starts its total at nothing.
    if self.usage.is_some() && now.saturating_sub(self.spent_checked) >= DATE_CHECK {
      self.spent_checked = now;
      self.spent.roll(&paths::today());
    }

    if let Some(since) = self.pending_resize
      && now.saturating_sub(since) >= RESIZE_SETTLE
    {
      self.pending_resize = None;
      let (rows, cols) = self.agent_size;
      for agent in &mut self.registry.agents {
        agent.resize(rows, cols);
      }
    }

    if let Some(shutdown) = &self.shutdown
      && now >= shutdown.hard_deadline
    {
      log::warn!("shutdown is taking too long, killing what is left");
      self.kill_all();
    }
    self.refresh_findings();
  }

  fn refresh_findings(&mut self) {
    let dir = self.loaded.findings_dir();
    let signature = findings::dir_signature(&dir);
    if signature != self.findings_signature {
      self.findings_signature = signature;
      self.findings = findings::newest(&dir, 12);
    }
  }

  /// Parses waiting output of every agent. True when some is still queued.
  pub fn pump(&mut self) -> bool {
    let now = self.now();
    let mut more = false;
    for agent in &mut self.registry.agents {
      more |= agent.pump(now);
    }
    more
  }

  pub fn on_pty_eof(&mut self, id: u64) {
    let now = self.now();
    if let Some(agent) = self.registry.by_id_mut(id) {
      agent.pump(now);
      agent.check_process(now);
    }
  }

  /// Figures from the sampler thread.
  pub fn on_sample(&mut self, sample: sampler::Sample) {
    let now = self.now();
    self.machine = Some(sample.machine);
    for s in sample.agents {
      if let Some(agent) = self.registry.by_id_mut(s.id) {
        agent.telemetry.add_sample(now, s.cpu, s.rss, s.children);
      }
    }
  }

  /// New figures from an agent's export file. The last ones of an agent
  /// that has ended go into the totals.
  pub fn on_usage(&mut self, id: u64, usage: usage::Usage, last: bool) {
    let now = self.now();
    if last && !usage.is_empty() {
      self.spent.roll(&paths::today());
      self.spent.add(&usage);
    }
    if let Some(agent) = self.registry.by_id_mut(id) {
      agent.usage_counted |= last;
      agent.telemetry.set_usage(now, usage);
    }
  }

  /// What kevin's agents used today and this month: those that have ended,
  /// and the others as far as their files say. None when token counts are off.
  pub fn spent(&self) -> Option<usage::Spent> {
    self.usage.as_ref()?;
    let mut spent = self.spent.clone();
    let open = self.registry.agents.iter().filter(|a| !a.usage_counted);
    for usage in open.filter_map(|a| a.telemetry.usage()) {
      if !usage.is_empty() {
        spent.add(usage);
      }
    }
    Some(spent)
  }

  /// Asks for the last read of the export file of every agent that has ended.
  fn finish_usage(&mut self) {
    let Some(reader) = &self.usage else {
      return;
    };
    for agent in &mut self.registry.agents {
      if agent.export_watched && agent.ended.is_some() {
        agent.export_watched = false;
        reader.finish(agent.id);
      }
    }
  }

  /// The pane changed size. `rows` and `cols` are what an agent's terminal gets.
  pub fn set_agent_size(&mut self, rows: u16, cols: u16) {
    if self.agent_size != (rows, cols) {
      self.agent_size = (rows, cols);
      self.pending_resize = Some(self.now());
    }
  }

  /// Gives one agent the pane's size at once, without waiting for the size to
  /// hold still. This is for the agent the user is looking at.
  pub fn resize_now(&mut self, id: u64) {
    let (rows, cols) = self.agent_size;
    if let Some(agent) = self.registry.by_id_mut(id) {
      agent.resize(rows, cols);
    }
  }

  /// Closes every agent, then lets the main loop end. With `step`, each stage
  /// of the close sequence gets that long in place of the configured time.
  pub fn begin_shutdown(&mut self, step: Option<Duration>) {
    if self.shutdown.is_some() {
      return;
    }
    let now = self.now();
    let c = &self.loaded.config.close;
    let each =
      step.unwrap_or(config::secs(c.exit_timeout_secs).max(config::secs(c.term_timeout_secs)));
    self.shutdown = Some(Shutdown {
      step,
      hard_deadline: now + each * 2 + Duration::from_secs(3),
    });
    log::info!(
      "shutting down, closing {} agent(s)",
      self.registry.agents.iter().filter(|a| a.alive()).count()
    );
    let exit_input = self.loaded.config.close.exit_input.clone();
    let mut scan = TagScan::new(&mut self.procs);
    // A shutdown does not wait for findings to be brought up to date.
    for agent in &mut self.registry.agents {
      agent.begin_close(now, &exit_input, None, &mut scan);
    }
  }

  /// Stops every agent's processes right now.
  pub fn kill_all(&mut self) {
    let mut scan = TagScan::new(&mut self.procs);
    for agent in &mut self.registry.agents {
      agent.kill_everything(&mut scan);
    }
  }

  /// Starts closing one agent. Returns a sentence about what was done.
  pub fn close_agent(&mut self, name: &str) -> std::result::Result<String, String> {
    let now = self.now();
    let exit_input = self.loaded.config.close.exit_input.clone();
    let wrap_up = self.loaded.config.close.wrap_up_input.clone();
    let known = self.known_agents();
    let mut scan = TagScan::new(&mut self.procs);
    let Some(agent) = self.registry.by_name_mut(name) else {
      return Err(format!("No agent named {name}. {known}"));
    };
    if !agent.alive() {
      return Ok(format!("Agent {name} has already ended."));
    }
    if agent.state() != State::Done {
      agent.closed_by_user = true;
    }
    // A line typed into a question could be taken as its answer.
    let typed_into = agent.follow_up || agent.wrapping_up();
    if agent.state() == State::Done && typed_into && self.patterns.matches(&agent.screen) {
      return Err(format!(
        "Agent {name} is waiting for an answer. Attach and answer it, then close it."
      ));
    }
    Ok(
      match agent.begin_close(now, &exit_input, Some(&wrap_up), &mut scan) {
        Closing::WrappingUp => format!(
          "Asked {name} to update its findings. It closes when the file is saved. x again closes it now."
        ),
        Closing::Leaving | Closing::Nothing => format!("Closing agent {name}."),
      },
    )
  }

  /// How many open agents were given more work after their findings.
  pub fn follow_ups(&self) -> usize {
    let open = self.registry.agents.iter().filter(|a| a.alive());
    open.filter(|a| a.follow_up).count()
  }

  /// Removes a finished agent's row. False when something of it is still running.
  pub fn dismiss(&mut self, id: u64) -> bool {
    let now = self.now();
    // Its export file is read and removed even though its row goes away.
    self.finish_usage();
    let mut scan = TagScan::new(&mut self.procs);
    let settled = self
      .registry
      .by_id_mut(id)
      .is_some_and(|agent| agent.settle(now, &mut scan));
    settled && self.registry.remove(id).is_some()
  }

  fn known_agents(&self) -> String {
    let names = self.registry.names();
    if names.is_empty() {
      "There are no agents yet.".to_string()
    } else {
      format!("Known agents: {}.", names.join(", "))
    }
  }

  /// The findings path as the agent is told it: relative to the launch
  /// directory when it is inside it.
  fn findings_paths(&self, name: &str) -> (String, PathBuf) {
    let abs = self
      .loaded
      .findings_dir()
      .join(findings::file_name(&paths::today(), name));
    let rel = match abs.strip_prefix(&self.loaded.launch_dir) {
      Ok(rel) => rel.to_string_lossy().into_owned(),
      Err(_) => abs.to_string_lossy().into_owned(),
    };
    (rel, abs)
  }

  /// Writes the task file and builds the agent's command line.
  fn command_line(
    &self,
    name: &str,
    tag: &str,
    task: &str,
    findings_rel: &str,
    findings_abs: &Path,
    export: Option<&Path>,
  ) -> std::result::Result<CommandLine, String> {
    let program = resolve_agent_cmd(&self.loaded, &self.helper)
      .map_err(|e| format!("{e}. {}", self.config_hint()))?;
    let full = self
      .loaded
      .preamble()
      .replace("{findings_path}", findings_rel)
      .replace("{task}", task);
    let task_file = paths::tasks_dir().join(format!("{}-{name}.md", paths::today()));
    std::fs::write(&task_file, &full)
      .map_err(|e| format!("cannot write the task file {}: {e}", task_file.display()))?;
    let _ = paths::make_private(&task_file);

    let mut args: Vec<OsString> = self
      .loaded
      .config
      .agent_args
      .iter()
      .map(OsString::from)
      .collect();
    if let Some(file) = export {
      let file = file.to_string_lossy();
      let export_args = self.loaded.config.usage.export_args.iter();
      args.extend(export_args.map(|arg| OsString::from(arg.replace(EXPORT_FILE_SLOT, &file))));
    }
    let mut type_task = None;
    match self.loaded.config.task_delivery {
      TaskDelivery::PromptFile => {
        args.push("--prompt-file".into());
        args.push(task_file.into_os_string());
      }
      TaskDelivery::Arg => {
        args.push("--".into());
        args.push(full.into());
      }
      TaskDelivery::Type => type_task = Some(full),
    }
    let env = vec![
      ("KEVIN_AGENT".to_string(), name.to_string()),
      (
        "KEVIN_FINDINGS".to_string(),
        findings_abs.to_string_lossy().into_owned(),
      ),
      (procs::TAG_VAR.to_string(), tag.to_string()),
      ("TERM".to_string(), "xterm-256color".to_string()),
    ];
    Ok(CommandLine {
      helper: self.helper.clone(),
      program,
      args,
      env,
      type_task,
    })
  }

  /// Starts an agent. Returns its id and any warnings, or a sentence saying
  /// why it was not started.
  pub fn spawn(
    &mut self,
    name: Option<&str>,
    task: &str,
    claims: &[String],
  ) -> std::result::Result<(u64, Vec<String>), String> {
    if self.shutdown.is_some() {
      return Err("kevin is shutting down.".to_string());
    }
    let task = task.trim();
    if task.is_empty() {
      return Err("The task is empty. Give the agent a complete brief.".to_string());
    }
    let limit = self.loaded.config.max_agents;
    if self.registry.running() >= limit {
      return Err(format!(
        "Already running {limit} agents (the limit). Ask the user before starting more."
      ));
    }

    let base = match name.map(registry::sanitise) {
      Some(clean) if !clean.is_empty() => clean,
      _ => registry::from_task(task),
    };
    let findings_dir = self.loaded.findings_dir();
    let today = paths::today();
    // D11: a findings file of today with this name belongs to an earlier agent.
    let name = registry::unique(&base, |candidate| {
      self.registry.by_name(candidate).is_some()
        || findings_dir
          .join(findings::file_name(&today, candidate))
          .exists()
    });

    let claims: Vec<String> = claims
      .iter()
      .map(|c| c.trim().trim_start_matches("./").to_string())
      .filter(|c| !c.is_empty())
      .collect();
    let mut warnings = Vec::new();
    for claim in &claims {
      // TODO(v2): hard note locking would refuse the spawn here.
      if let Some(other) = self
        .registry
        .agents
        .iter()
        .find(|a| a.state().is_running() && a.claims.contains(claim))
      {
        warnings.push(format!("Warning: {claim} is already claimed by the running agent {}. Two agents editing one note means the last write wins.", other.name));
      }
    }

    let id = self.registry.next_id();
    let tag = format!("{}-{id}", std::process::id());
    let (findings_rel, findings_abs) = self.findings_paths(&name);
    let export = self
      .usage
      .is_some()
      .then(|| paths::usage_dir().join(format!("{today}-{name}.json")));
    if let Some(file) = &export {
      // One left over from a manager that crashed would be read as this agent's.
      let _ = std::fs::remove_file(file);
    }
    let command = self.command_line(
      &name,
      &tag,
      task,
      &findings_rel,
      &findings_abs,
      export.as_deref(),
    );
    let record = self
      .loaded
      .config
      .debug
      .record_pty
      .then(|| paths::pty_record_dir().join(format!("{today}-{name}.raw")));
    let start = Start {
      id,
      number: self.registry.free_number(),
      name,
      tag,
      task: task.to_string(),
      claims,
      findings_rel,
      findings_abs,
      cwd: self.loaded.launch_dir.clone(),
      rows: self.agent_size.0,
      cols: self.agent_size.1,
      scrollback: self.loaded.config.ui.scrollback_lines,
      now: self.now(),
      record,
      export,
    };
    let mut agent = Agent::start(start, command, &self.events);
    if let (Some(reader), Some(file), true) = (&self.usage, &agent.export, agent.alive()) {
      reader.watch(usage::Watch {
        id,
        name: agent.name.clone(),
        file: file.clone(),
      });
      agent.export_watched = true;
    }
    self.registry.agents.push(agent);
    Ok((id, warnings))
  }

  fn info(&self, agent: &Agent) -> AgentInfo {
    let now = self.now();
    AgentInfo {
      name: agent.name.clone(),
      number: agent.number,
      state: agent.state(),
      task: agent.task.clone(),
      running_secs: agent.running_secs(now),
      last_output_secs: agent.last_output_secs(now),
      findings_path: agent.findings_rel.clone(),
      claims: agent.claims.clone(),
      pid: agent.pid,
      exit_code: agent.exit_code,
      note: agent.note.clone(),
    }
  }

  /// The recursion guard (plan 3.5): the name of the agent the calling
  /// process belongs to, if any.
  fn caller_agent(&mut self, pid: Option<u32>) -> Option<String> {
    let pid = pid?;
    let roots: Vec<(u32, &str)> = self
      .registry
      .agents
      .iter()
      .filter(|a| a.alive())
      .filter_map(|a| Some((a.pid?, a.tag.as_str())))
      .collect();
    if roots.is_empty() {
      return None;
    }
    let index = self.procs.as_mut()?.inside(pid, &roots)?;
    let root_pid = roots[index].0;
    self
      .registry
      .agents
      .iter()
      .find(|a| a.pid == Some(root_pid))
      .map(|a| a.name.clone())
  }

  /// Answers one socket request.
  pub fn handle(&mut self, request: Request) -> Value {
    if request.via.as_deref() == Some("mcp") && !matches!(request.op, Op::Hello | Op::Bye) {
      self.shim.calls += 1;
    }
    if matches!(
      request.op,
      Op::Spawn { .. } | Op::Send { .. } | Op::Close { .. }
    ) && let Some(agent) = self.caller_agent(request.pid)
    {
      log::warn!("refused a request from inside agent {agent}");
      return ipc::error(format!(
        "This request comes from inside the agent {agent}. Agents cannot start, close or type into agents."
      ));
    }
    match request.op {
      Op::Ping => json!({
        "ok": true,
        "pid": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "agents": self.registry.agents.len(),
        "running": self.registry.running(),
        "uptime_secs": self.now().as_secs(),
        "spent": self.spent(),
        "launch_dir": self.loaded.launch_dir,
        "findings_dir": self.loaded.findings_dir(),
        "shim_up": self.shim.since.is_some(),
        "shim_calls": self.shim.calls,
      }),
      Op::Hello => {
        self.shim.since = Some(self.now());
        json!({"ok": true})
      }
      Op::Bye => {
        self.shim.since = None;
        json!({"ok": true})
      }
      Op::Spawn { name, task, claims } => match self.spawn(name.as_deref(), &task, &claims) {
        Err(reason) => ipc::error(reason),
        Ok((id, warnings)) => {
          let agent = self.registry.by_id(id).expect("the agent was just added");
          if agent.state() == State::Failed {
            // C15: the row stays in the list, and the caller is told why.
            let reason = agent
              .note
              .clone()
              .unwrap_or_else(|| "unknown reason".to_string());
            return ipc::error(format!("Could not start agent {}: {reason}.", agent.name));
          }
          json!({"ok": true, "agent": self.info(agent), "warnings": warnings})
        }
      },
      Op::List => {
        let agents: Vec<AgentInfo> = self.registry.agents.iter().map(|a| self.info(a)).collect();
        json!({"ok": true, "agents": agents})
      }
      Op::Result { name } => self.result(&name),
      Op::Send { name, text } => {
        let typed = self.registry.by_name_mut(&name);
        match typed.map(|agent| agent.type_in(text.as_bytes())) {
          None => ipc::error(format!("No agent named {name}. {}", self.known_agents())),
          Some(true) => json!({"ok": true}),
          Some(false) => ipc::error(format!(
            "Agent {name} has ended, so nothing can be typed into it."
          )),
        }
      }
      Op::Close { name } => match self.close_agent(&name) {
        Ok(message) => json!({"ok": true, "message": message}),
        Err(reason) => ipc::error(reason),
      },
      Op::Dump { name } => match self.registry.by_name(&name) {
        None => ipc::error(format!("No agent named {name}. {}", self.known_agents())),
        Some(agent) => {
          let (rows, cols) = agent.screen.size();
          // What the waiting patterns look at, and what each one makes of it.
          let scanned = agent.shown_tail(self.patterns.scan_lines());
          let patterns: Vec<Value> = self
            .patterns
            .report(&scanned)
            .into_iter()
            .map(|(pattern, matches)| json!({"pattern": pattern, "matches": matches}))
            .collect();
          json!({
            "ok": true,
            "name": agent.name,
            "state": agent.state(),
            "rows": rows,
            "cols": cols,
            "lines": agent.shown_lines(),
            "scanned": scanned,
            "patterns": patterns,
            "telemetry": agent.telemetry.stats(),
          })
        }
      },
    }
  }

  fn result(&self, name: &str) -> Value {
    let max = self.loaded.config.mcp.result_max_bytes;
    let read = |path: &Path, shown: &str, state: Option<State>| match findings::read_capped(
      path, max,
    ) {
      Ok((text, truncated)) => json!({
        "ok": true, "finished": true, "state": state, "findings_path": shown, "text": text, "truncated": truncated, "max_bytes": max,
      }),
      Err(_) => {
        json!({"ok": true, "finished": true, "state": state, "findings_path": shown, "missing": true})
      }
    };
    if let Some(agent) = self.registry.by_name(name) {
      return match agent.state() {
        State::Done | State::Closed => read(
          &agent.findings_abs,
          &agent.findings_rel,
          Some(agent.state()),
        ),
        state => {
          let now = self.now();
          json!({
            "ok": true,
            "finished": false,
            "state": state,
            "note": agent.note,
            "running_secs": agent.running_secs(now),
            "last_output_secs": agent.last_output_secs(now),
            "findings_path": agent.findings_rel,
            "tail": agent.shown_tail(TAIL_LINES),
          })
        }
      };
    }
    // An agent from an earlier day, or from before this manager started.
    let dir = self.loaded.findings_dir();
    match findings::newest_for(&dir, name) {
      Some(path) => {
        let shown = match path.strip_prefix(&self.loaded.launch_dir) {
          Ok(rel) => rel.to_string_lossy().into_owned(),
          Err(_) => path.to_string_lossy().into_owned(),
        };
        read(&path, &shown, None)
      }
      None => ipc::error(format!("No agent named {name}. {}", self.known_agents())),
    }
  }
}

/// Finds the agent program: a path as given, else on `PATH`, else next to
/// the kevin program itself (C8).
pub fn resolve_agent_cmd(
  loaded: &Loaded,
  kevin_program: &Path,
) -> std::result::Result<PathBuf, String> {
  let cmd = &loaded.config.agent_cmd;
  let is_program = |p: &Path| {
    p.metadata()
      .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
  };
  if cmd.contains('/') {
    let path = paths::expand_tilde(cmd);
    let path = if path.is_absolute() {
      path
    } else {
      loaded.launch_dir.join(path)
    };
    return if is_program(&path) {
      Ok(path)
    } else {
      Err(format!(
        "agent_cmd {} is not a program that can be run",
        path.display()
      ))
    };
  }
  let on_path = std::env::var_os("PATH")
    .into_iter()
    .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>());
  let beside = kevin_program.parent().map(Path::to_path_buf);
  on_path
    .chain(beside)
    .map(|dir| dir.join(cmd))
    .find(|candidate| is_program(candidate))
    .ok_or_else(|| format!("agent_cmd \"{cmd}\" was not found on PATH"))
}

fn start_signal_thread(events: Sender<Event>) -> Result<()> {
  use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
  let mut signals = signal_hook::iterator::Signals::new([SIGHUP, SIGINT, SIGTERM])
    .context("cannot install signal handlers")?;
  std::thread::spawn(move || {
    for signal in signals.forever() {
      if events.send(Event::Signal(signal)).is_err() {
        return;
      }
    }
  });
  Ok(())
}

/// Runs the manager until it is asked to quit. Returns the exit code.
pub fn run(loaded: Loaded, options: Options) -> Result<i32> {
  paths::ensure_private_dir(&paths::kevin_home()).context("cannot create kevin's own directory")?;
  if let Err(e) = crate::logfile::init(&paths::log_file()) {
    eprintln!("kevin: no log file: {e}");
  }
  let socket = loaded.socket_path();
  let listener = ipc::server::bind(&socket)?;
  log::info!(
    "kevin {} started, pid {}, socket {}",
    env!("CARGO_PKG_VERSION"),
    std::process::id(),
    socket.display()
  );

  let (events, inbox) = mpsc::channel::<Event>();
  start_signal_thread(events.clone())?;
  let deliver = events.clone();
  ipc::server::serve(listener, move |request, reply| {
    deliver.send(Event::Ipc(request, reply)).is_ok()
  });

  let outcome = main_loop(loaded, options, events, inbox);
  let _ = std::fs::remove_file(&socket);
  log::info!("kevin stopped");
  outcome
}

fn main_loop(
  loaded: Loaded,
  options: Options,
  events: Sender<Event>,
  inbox: mpsc::Receiver<Event>,
) -> Result<i32> {
  let mut ui = if options.headless {
    None
  } else {
    Some(tui::Tui::start(events.clone(), &loaded.config)?)
  };
  let agent_size = match (&ui, options.size) {
    (Some(ui), _) => ui.agent_size(),
    (None, Some((cols, rows))) => (rows, cols),
    (None, None) => (HEADLESS_SIZE.1, HEADLESS_SIZE.0),
  };
  let mut manager = Manager::new(loaded, events, agent_size)?;
  manager.refresh_findings();
  // Say so at once, not at the first spawn from another pane.
  if let Some(problem) = manager.startup_problem() {
    log::warn!("{problem}");
    match &mut ui {
      Some(ui) => ui.set_notice(problem),
      None => eprintln!("kevin: {problem}"),
    }
  }

  let mut next_tick = Instant::now() + manager.tick_interval();
  let mut last_frame = Instant::now() - FRAME;
  let mut dirty = true;
  let mut backlog = false;
  let mut code = 0;

  loop {
    let now = Instant::now();
    let mut deadline = next_tick;
    if dirty && ui.is_some() {
      deadline = deadline.min(last_frame + FRAME);
    }
    let wait = if backlog {
      Duration::ZERO
    } else {
      deadline.saturating_duration_since(now)
    };
    match inbox.recv_timeout(wait) {
      Ok(Event::PtyData(_, flag)) => {
        flag.store(false, Ordering::SeqCst);
        dirty = true;
      }
      Ok(Event::PtyEof(id)) => {
        manager.on_pty_eof(id);
        dirty = true;
      }
      Ok(Event::Ipc(request, reply)) => {
        let _ = reply.send(manager.handle(request));
        dirty = true;
      }
      Ok(Event::Sample(sample)) => {
        manager.on_sample(sample);
        dirty = true;
      }
      Ok(Event::Usage(id, usage, last)) => {
        manager.on_usage(id, usage, last);
        dirty = true;
      }
      Ok(Event::Signal(signal)) => {
        log::info!("signal {signal}");
        if manager.shutting_down() {
          // A second signal: stop waiting.
          manager.kill_all();
        } else {
          manager.begin_shutdown(Some(SIGNAL_STEP));
          next_tick = Instant::now();
        }
        code = 128 + signal;
        dirty = true;
      }
      Ok(Event::Term(event)) => {
        if let Some(ui) = &mut ui {
          let was_shutting_down = manager.shutting_down();
          ui.on_event(event, &mut manager);
          if manager.shutting_down() && !was_shutting_down {
            next_tick = Instant::now();
          }
        }
        dirty = true;
      }
      Err(RecvTimeoutError::Timeout) => {}
      Err(RecvTimeoutError::Disconnected) => break,
    }

    backlog = manager.pump();

    if Instant::now() >= next_tick {
      manager.tick();
      next_tick = Instant::now() + manager.tick_interval();
      dirty = true;
    }
    if manager.finished() {
      break;
    }
    if let Some(ui) = &mut ui
      && dirty
      && last_frame.elapsed() >= FRAME
    {
      ui.draw(&manager)?;
      last_frame = Instant::now();
      dirty = false;
    }
  }
  // The terminal is restored when `ui` is dropped, the agents' handles kill
  // on drop if anything is somehow still alive.
  drop(ui);
  Ok(code)
}
