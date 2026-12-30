//! The config file. Every key has a default, so the file is optional.
//!
//! Looked up in this order: `--config <path>`, `./kevin.toml`,
//! `$XDG_CONFIG_HOME/kevin/config.toml` (normally `~/.config/kevin/config.toml`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::error::{Context, Result};
use crate::fail;
use crate::paths;

/// What a done agent that got more work is asked before it is closed.
pub const DEFAULT_WRAP_UP: &str = "This session is about to be closed. Update your findings file \
{findings_path} so that it also covers what you did after you first wrote it. Keep its layout. \
Then stop.";

/// The preamble put in front of every task. Spec section 7.4, word for word.
pub const DEFAULT_PREAMBLE: &str = "\
You are a background agent started by kevin. Nobody is watching this
session live, so work on your own and only stop to ask when you truly cannot
continue.

Rules:
1. Only edit the notes or files named in the task. Do not touch others.
2. When the work is finished, write your findings to this file as your very
   last step: {findings_path}
   Use this layout: a one-line summary, then \"## What I found\", then
   \"## What I changed\" (list files), then \"## Open questions\". Keep it short.
   The main session will read it later, so write for a reader who has not
   seen this conversation.
3. After writing the findings file, stop. Do not start new work.

Task:
{task}
";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskDelivery {
  PromptFile,
  Arg,
  Type,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
  /// Where agents start. Defaults to the directory the manager was started in.
  pub launch_dir: Option<String>,
  pub agent_cmd: String,
  pub agent_args: Vec<String>,
  pub task_delivery: TaskDelivery,
  /// Relative to `launch_dir` unless absolute.
  pub findings_dir: String,
  pub max_agents: usize,
  /// Socket path. `KEVIN_SOCKET` wins over this.
  pub socket: Option<String>,
  pub status: Status,
  pub close: Close,
  pub ui: Ui,
  pub mcp: Mcp,
  pub task: Task,
  pub usage: Usage,
  pub debug: Debug,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Status {
  pub quiet_after_secs: f64,
  /// How long the Screen must hold still before the waiting patterns are tried.
  pub waiting_after_secs: f64,
  pub waiting_scan_lines: usize,
  pub waiting_patterns: Vec<String>,
  pub done_grace_secs: f64,
  /// Length of the manager's tick. Tests shorten it.
  pub tick_secs: f64,
  /// How often CPU and memory are read from the process table, and how
  /// often the export files are looked at.
  pub sample_secs: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Close {
  pub auto_close: bool,
  pub exit_input: String,
  /// Typed into a done agent that was given more work after its findings,
  /// when it is closed. `exit_input` follows once the findings file has
  /// been saved again. `{findings_path}` is filled in. Empty: no wrap-up.
  pub wrap_up_input: String,
  /// How long the findings file may take to be saved again. After that the
  /// agent is left open.
  pub wrap_up_timeout_secs: f64,
  pub exit_timeout_secs: f64,
  /// Time between `SIGTERM` and `SIGKILL`.
  pub term_timeout_secs: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ui {
  pub detach_key: String,
  pub scrollback_lines: usize,
  pub theme: String,
  pub truecolor: Truecolor,
}

/// Whether the colours are sent as 24-bit values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Truecolor {
  /// Decide from what the terminal says about itself.
  #[default]
  Auto,
  Always,
  /// The nearest of the 256 standard colours.
  Never,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mcp {
  pub result_max_bytes: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Task {
  /// Replaces the built-in preamble. `{findings_path}` and `{task}` are filled in.
  pub preamble: Option<String>,
  /// For `task_delivery = "type"`: how long the Screen must hold still
  /// before the task is pasted.
  pub type_after_quiet_secs: Option<f64>,
}

/// Token counts. They come from a file the agent CLI writes itself.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Usage {
  /// Arguments that make the agent CLI write its export file. `{file}` is
  /// replaced with a path under `~/.kevin/usage/`. Empty: no token counts.
  pub export_args: Vec<String>,
  /// Keep each export file after its agent has ended. It holds the whole
  /// conversation, so it is removed unless this is set.
  pub keep_files: bool,
}

/// What stands for the export file's path in `usage.export_args`.
pub const EXPORT_FILE_SLOT: &str = "{file}";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Debug {
  /// Write each agent's raw terminal output to `~/.kevin/pty/`.
  pub record_pty: bool,
}

impl Default for Config {
  fn default() -> Self {
    Config {
      launch_dir: None,
      agent_cmd: "devin-fed".to_string(),
      agent_args: Vec::new(),
      task_delivery: TaskDelivery::PromptFile,
      findings_dir: "agents/findings".to_string(),
      max_agents: 8,
      socket: None,
      status: Status::default(),
      close: Close::default(),
      ui: Ui::default(),
      mcp: Mcp::default(),
      task: Task::default(),
      usage: Usage::default(),
      debug: Debug::default(),
    }
  }
}

impl Default for Status {
  fn default() -> Self {
    Status {
      quiet_after_secs: 20.0,
      waiting_after_secs: 3.0,
      waiting_scan_lines: 6,
      waiting_patterns: Vec::new(),
      done_grace_secs: 5.0,
      tick_secs: 1.0,
      sample_secs: 2.0,
    }
  }
}

impl Default for Close {
  fn default() -> Self {
    Close {
      auto_close: false,
      exit_input: "/exit\r".to_string(),
      wrap_up_input: DEFAULT_WRAP_UP.to_string(),
      wrap_up_timeout_secs: 300.0,
      exit_timeout_secs: 10.0,
      term_timeout_secs: 5.0,
    }
  }
}

impl Default for Ui {
  fn default() -> Self {
    Ui {
      detach_key: "ctrl-]".to_string(),
      scrollback_lines: 5000,
      theme: "nord".to_string(),
      truecolor: Truecolor::Auto,
    }
  }
}

impl Default for Mcp {
  fn default() -> Self {
    Mcp {
      result_max_bytes: 32768,
    }
  }
}

/// Turns a number of seconds from the config into a `Duration`.
pub fn secs(value: f64) -> Duration {
  Duration::from_secs_f64(value.clamp(0.0, 86_400.0 * 365.0))
}

/// A config together with where it came from and the paths worked out from it.
#[derive(Debug, Clone)]
pub struct Loaded {
  pub config: Config,
  /// The file it was read from. `None` means built-in defaults.
  pub source: Option<PathBuf>,
  /// Absolute directory agents start in.
  pub launch_dir: PathBuf,
}

impl Loaded {
  /// Loads the config. `explicit` is the `--config` argument.
  pub fn load(explicit: Option<&Path>) -> Result<Loaded> {
    let cwd = std::env::current_dir().context("cannot read the current directory")?;
    let source = match explicit {
      Some(path) => {
        if !path.is_file() {
          fail!("config file {} does not exist", path.display());
        }
        Some(path.to_path_buf())
      }
      None => candidates(&cwd).into_iter().find(|p| p.is_file()),
    };
    let config = match &source {
      Some(path) => {
        let text =
          std::fs::read_to_string(path).context(format!("cannot read {}", path.display()))?;
        parse(&text).context(format!("in {}", path.display()))?
      }
      None => Config::default(),
    };
    Loaded::from_config(config, source, &cwd)
  }

  /// Builds the derived paths. `cwd` is what a relative `launch_dir` is relative to.
  pub fn from_config(config: Config, source: Option<PathBuf>, cwd: &Path) -> Result<Loaded> {
    let launch_dir = match &config.launch_dir {
      Some(dir) => {
        let dir = paths::expand_tilde(dir);
        if dir.is_absolute() {
          dir
        } else {
          cwd.join(dir)
        }
      }
      None => cwd.to_path_buf(),
    };
    Ok(Loaded {
      config,
      source,
      launch_dir,
    })
  }

  /// The findings directory as an absolute path.
  pub fn findings_dir(&self) -> PathBuf {
    let dir = paths::expand_tilde(&self.config.findings_dir);
    if dir.is_absolute() {
      dir
    } else {
      self.launch_dir.join(dir)
    }
  }

  /// The socket path: `KEVIN_SOCKET`, then the config, then `~/.kevin/kevin.sock`.
  pub fn socket_path(&self) -> PathBuf {
    if let Some(path) = std::env::var_os("KEVIN_SOCKET").filter(|p| !p.is_empty()) {
      return PathBuf::from(path);
    }
    match &self.config.socket {
      Some(path) => paths::expand_tilde(path),
      None => paths::default_socket(),
    }
  }

  pub fn preamble(&self) -> &str {
    self
      .config
      .task
      .preamble
      .as_deref()
      .unwrap_or(DEFAULT_PREAMBLE)
  }
}

/// Parses config text and checks the values that can be wrong.
pub fn parse(text: &str) -> Result<Config> {
  let config: Config = toml::from_str(text)?;
  validate(&config)?;
  Ok(config)
}

fn validate(config: &Config) -> Result<()> {
  if config.agent_cmd.trim().is_empty() {
    fail!("agent_cmd is empty");
  }
  if config.max_agents == 0 {
    fail!("max_agents must be at least 1");
  }
  for (key, value) in [
    ("status.quiet_after_secs", config.status.quiet_after_secs),
    (
      "status.waiting_after_secs",
      config.status.waiting_after_secs,
    ),
    ("status.done_grace_secs", config.status.done_grace_secs),
    ("close.exit_timeout_secs", config.close.exit_timeout_secs),
    (
      "close.wrap_up_timeout_secs",
      config.close.wrap_up_timeout_secs,
    ),
    ("close.term_timeout_secs", config.close.term_timeout_secs),
  ] {
    if !value.is_finite() || value < 0.0 {
      fail!("{key} must be zero or more");
    }
  }
  // Below this the process table cannot give a CPU figure.
  if !config.status.sample_secs.is_finite() || config.status.sample_secs < 0.25 {
    fail!("status.sample_secs must be at least 0.25");
  }
  if !config.status.tick_secs.is_finite() || config.status.tick_secs < 0.01 {
    fail!("status.tick_secs must be at least 0.01");
  }
  for pattern in &config.status.waiting_patterns {
    regex_lite::Regex::new(pattern)
      .context(format!("status.waiting_patterns: bad pattern {pattern:?}"))?;
  }
  if let Err(problem) = crate::tui::encode::detach_byte(&config.ui.detach_key) {
    fail!("ui.detach_key: {problem}");
  }
  if config.ui.theme != "nord" {
    fail!("ui.theme: only \"nord\" is available");
  }
  let export = &config.usage.export_args;
  if !export.is_empty() && !export.iter().any(|arg| arg.contains(EXPORT_FILE_SLOT)) {
    fail!("usage.export_args must hold {EXPORT_FILE_SLOT}, which stands for the file's path");
  }
  Ok(())
}

fn candidates(cwd: &Path) -> Vec<PathBuf> {
  let mut list = vec![cwd.join("kevin.toml")];
  let xdg = std::env::var_os("XDG_CONFIG_HOME")
    .filter(|d| !d.is_empty())
    .map(PathBuf::from)
    .or_else(|| paths::home_dir().map(|h| h.join(".config")));
  if let Some(dir) = xdg {
    list.push(dir.join("kevin").join("config.toml"));
  }
  list
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn defaults_match_the_spec() {
    let c = parse("").unwrap();
    assert_eq!(c.agent_cmd, "devin-fed");
    assert!(c.agent_args.is_empty());
    assert_eq!(c.task_delivery, TaskDelivery::PromptFile);
    assert_eq!(c.findings_dir, "agents/findings");
    assert_eq!(c.max_agents, 8);
    assert_eq!(c.status.quiet_after_secs, 20.0);
    assert_eq!(c.status.waiting_scan_lines, 6);
    assert!(c.status.waiting_patterns.is_empty());
    assert_eq!(c.status.done_grace_secs, 5.0);
    assert!(!c.close.auto_close);
    assert_eq!(c.close.exit_input, "/exit\r");
    assert_eq!(c.close.exit_timeout_secs, 10.0);
    assert_eq!(c.ui.detach_key, "ctrl-]");
    assert_eq!(c.ui.scrollback_lines, 5000);
    assert_eq!(c.mcp.result_max_bytes, 32768);
    assert!(c.usage.export_args.is_empty());
    assert!(!c.usage.keep_files);
    assert_eq!(c.close.wrap_up_input, DEFAULT_WRAP_UP);
    assert!(DEFAULT_WRAP_UP.contains("{findings_path}"));
    // One line: a newline would submit half of it.
    assert!(!DEFAULT_WRAP_UP.contains('\n'));
    assert_eq!(c.close.wrap_up_timeout_secs, 300.0);
  }

  #[test]
  fn the_export_arguments_name_the_file() {
    let c = parse("[usage]\nexport_args = ['--export', '{file}']\nkeep_files = true").unwrap();
    assert_eq!(c.usage.export_args, ["--export", "{file}"]);
    assert!(c.usage.keep_files);
    assert!(parse("[usage]\nexport_args = ['--export={file}']").is_ok());
    assert!(
      parse("[usage]\nexport_args = ['--export']")
        .unwrap_err()
        .to_string()
        .contains("{file}")
    );
  }

  #[test]
  fn the_example_file_lists_the_defaults() {
    let example = parse(include_str!("../kevin.example.toml")).unwrap();
    let default = Config::default();
    assert_eq!(example.close.auto_close, default.close.auto_close);
    assert_eq!(example.close.wrap_up_input, default.close.wrap_up_input);
    assert_eq!(
      example.close.wrap_up_timeout_secs,
      default.close.wrap_up_timeout_secs
    );
    assert_eq!(example.close.exit_input, default.close.exit_input);
    assert_eq!(example.usage.export_args, default.usage.export_args);
    assert_eq!(example.usage.keep_files, default.usage.keep_files);
    assert_eq!(example.status.sample_secs, default.status.sample_secs);
  }

  /// The config for the work machine: the real agent CLI, with token
  /// counts on and done agents left open.
  #[test]
  fn the_work_file_is_what_the_work_machine_runs_with() {
    let work = parse(include_str!("../kevin.work.toml")).unwrap();
    assert_eq!(work.agent_cmd, "devin-fed");
    assert_eq!(work.usage.export_args, ["--export", "{file}"]);
    assert!(!work.usage.keep_files);
    assert!(!work.close.auto_close);
    assert_eq!(work.close.wrap_up_input, DEFAULT_WRAP_UP);
    // What is found on the machine is not set here, so that nothing in
    // this file stands in for it.
    assert_eq!(work.launch_dir, None);
    assert!(work.status.waiting_patterns.is_empty());
    assert!(work.agent_args.is_empty());
  }

  #[test]
  fn the_spec_example_parses() {
    let text = r#"
launch_dir = "~/notes"
agent_cmd = "devin-fed"
agent_args = []
task_delivery = "prompt_file"
findings_dir = "agents/findings"
max_agents = 8

[status]
quiet_after_secs = 20
waiting_scan_lines = 6
waiting_patterns = []
done_grace_secs = 5

[close]
auto_close = true
exit_input = "/exit\r"
exit_timeout_secs = 10

[ui]
detach_key = "ctrl-]"
scrollback_lines = 5000
theme = "nord"

[mcp]
result_max_bytes = 32768

[task]
"#;
    let c = parse(text).unwrap();
    assert_eq!(c.launch_dir.as_deref(), Some("~/notes"));
    assert_eq!(c.close.exit_input, "/exit\r");
  }

  #[test]
  fn fractions_and_the_dev_pattern() {
    let c =
      parse("[status]\nquiet_after_secs = 0.5\nwaiting_patterns = ['\\? waiting for input']\n")
        .unwrap();
    assert_eq!(secs(c.status.quiet_after_secs), Duration::from_millis(500));
    assert_eq!(
      c.status.waiting_patterns,
      vec![r"\? waiting for input".to_string()]
    );
  }

  #[test]
  fn mistakes_are_named() {
    assert!(
      parse("agent_cmdd = \"x\"")
        .unwrap_err()
        .to_string()
        .contains("agent_cmdd")
    );
    assert!(parse("max_agents = 0").is_err());
    assert!(parse("task_delivery = \"print\"").is_err());
    assert!(
      parse("[status]\nwaiting_patterns = ['(']")
        .unwrap_err()
        .to_string()
        .contains("bad pattern")
    );
    assert!(parse("[status]\nquiet_after_secs = -1").is_err());
  }

  #[test]
  fn paths_follow_launch_dir() {
    let cwd = Path::new("/work/here");
    let l = Loaded::from_config(Config::default(), None, cwd).unwrap();
    assert_eq!(l.launch_dir, cwd);
    assert_eq!(l.findings_dir(), cwd.join("agents/findings"));
    let c = parse("launch_dir = \"vault\"\nfindings_dir = \"/abs/f\"").unwrap();
    let l = Loaded::from_config(c, None, cwd).unwrap();
    assert_eq!(l.launch_dir, cwd.join("vault"));
    assert_eq!(l.findings_dir(), PathBuf::from("/abs/f"));
  }

  #[test]
  fn the_preamble_has_both_slots() {
    assert!(DEFAULT_PREAMBLE.contains("{findings_path}"));
    assert!(DEFAULT_PREAMBLE.trim_end().ends_with("{task}"));
    assert!(DEFAULT_PREAMBLE.starts_with("You are a background agent started by kevin."));
  }
}
