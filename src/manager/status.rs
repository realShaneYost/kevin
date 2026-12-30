//! Agent states and the rules for moving between them (spec section 7.1
//! and 8, with the changes D5 and D6 from the plan).
//!
//! [`Tracker`] is pure: it is told what happened and when, and it never looks
//! at a clock, a process or a file itself. That is what makes it testable.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::manager::screen::Screen;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
  /// Process launched, nothing printed yet.
  Starting,
  /// The screen changed recently.
  Working,
  /// Alive, but the screen has not changed for a while.
  Quiet,
  /// Quiet, and the screen matches a waiting pattern.
  NeedsInput,
  /// The findings file exists. The process may still be running.
  Done,
  /// Done, and the process has ended.
  Closed,
  /// The process ended without writing findings.
  Exited,
  /// The process could not be started.
  Failed,
}

impl State {
  /// The name used in the socket protocol.
  pub fn as_str(self) -> &'static str {
    match self {
      State::Starting => "starting",
      State::Working => "working",
      State::Quiet => "quiet",
      State::NeedsInput => "needs_input",
      State::Done => "done",
      State::Closed => "closed",
      State::Exited => "exited",
      State::Failed => "failed",
    }
  }

  /// The word shown to people. `closed` is shown as done.
  pub fn word(self) -> &'static str {
    match self {
      State::Starting => "starting",
      State::Working => "working",
      State::Quiet => "quiet",
      State::NeedsInput => "needs input",
      State::Done | State::Closed => "done",
      State::Exited => "exited",
      State::Failed => "failed",
    }
  }

  /// State is never shown by colour alone: each one has a glyph too.
  pub fn glyph(self) -> &'static str {
    match self {
      State::Starting => "·",
      State::Working => "●",
      State::Quiet => "◌",
      State::NeedsInput => "▲",
      State::Done | State::Closed => "✓",
      State::Exited | State::Failed => "✗",
    }
  }

  /// Still doing its task: counts against `max_agents`.
  pub fn is_running(self) -> bool {
    matches!(
      self,
      State::Starting | State::Working | State::Quiet | State::NeedsInput
    )
  }

  /// Nothing more will happen to this agent.
  pub fn is_final(self) -> bool {
    matches!(self, State::Closed | State::Exited | State::Failed)
  }
}

/// The two durations the tracker needs from the config.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
  /// Screen unchanged this long: quiet.
  pub quiet_after: Duration,
  /// Screen unchanged this long: try the waiting patterns.
  pub waiting_after: Duration,
}

/// One agent's state. All times are measured from the manager's start.
#[derive(Debug, Clone)]
pub struct Tracker {
  state: State,
  last_change: Duration,
  waiting_since: Option<Duration>,
}

impl Tracker {
  pub fn new(now: Duration) -> Tracker {
    Tracker {
      state: State::Starting,
      last_change: now,
      waiting_since: None,
    }
  }

  pub fn state(&self) -> State {
    self.state
  }

  /// When the screen text last changed.
  pub fn last_change(&self) -> Duration {
    self.last_change
  }

  /// Since when the agent has been waiting for the user, if it is.
  pub fn waiting_since(&self) -> Option<Duration> {
    if self.state == State::NeedsInput {
      self.waiting_since
    } else {
      None
    }
  }

  /// The agent printed something.
  pub fn on_output(&mut self, now: Duration) {
    if self.state == State::Starting {
      self.state = State::Working;
      self.last_change = now;
    }
  }

  /// The screen text is different from one tick ago.
  pub fn on_screen_change(&mut self, now: Duration) {
    self.last_change = now;
    if matches!(
      self.state,
      State::Starting | State::Quiet | State::NeedsInput
    ) {
      self.state = State::Working;
      self.waiting_since = None;
    }
  }

  /// Time passed. `waiting` says whether the screen matches a waiting
  /// pattern. It is only asked when the answer matters.
  ///
  /// `more_work` is true for a done agent that was given more work. It can
  /// stop at a question like any other, and is done again once the screen
  /// moves on.
  pub fn on_tick(
    &mut self,
    now: Duration,
    timing: Timing,
    more_work: bool,
    waiting: impl FnOnce() -> bool,
  ) {
    let watched = match self.state {
      State::Working | State::Quiet => true,
      State::Done => more_work,
      _ => false,
    };
    if !watched {
      return;
    }
    let still = now.saturating_sub(self.last_change);
    if still >= timing.waiting_after && waiting() {
      self.state = State::NeedsInput;
      // "Waiting on you" counts from when the screen stopped changing.
      self.waiting_since = Some(self.last_change);
    } else if self.state == State::Working && still >= timing.quiet_after {
      self.state = State::Quiet;
    }
  }

  /// The findings file exists and has stopped changing.
  pub fn on_findings(&mut self) {
    if self.state.is_running() {
      self.state = State::Done;
      self.waiting_since = None;
    }
  }

  /// The process ended. `findings_exist` covers an agent that wrote its
  /// findings and left before the grace period was over.
  pub fn on_exit(&mut self, findings_exist: bool) {
    self.waiting_since = None;
    self.state = match self.state {
      State::Done => State::Closed,
      s if s.is_running() => {
        if findings_exist {
          State::Closed
        } else {
          State::Exited
        }
      }
      other => other,
    };
  }

  /// The process could not be started.
  pub fn on_failed(&mut self) {
    self.state = State::Failed;
    self.waiting_since = None;
  }
}

/// The compiled `waiting_patterns` from the config.
pub struct Patterns {
  list: Vec<regex_lite::Regex>,
  scan_lines: usize,
}

impl Patterns {
  pub fn new(patterns: &[String], scan_lines: usize) -> Result<Patterns, String> {
    let mut list = Vec::new();
    for pattern in patterns {
      list.push(
        regex_lite::Regex::new(pattern)
          .map_err(|e| format!("bad waiting pattern {pattern:?}: {e}"))?,
      );
    }
    Ok(Patterns { list, scan_lines })
  }

  /// True when one of the last non-empty Screen lines matches a pattern.
  pub fn matches(&self, screen: &Screen) -> bool {
    if self.list.is_empty() {
      return false;
    }
    let lines = screen.tail(self.scan_lines);
    self.matches_lines(&lines)
  }

  /// How many lines from the bottom of the Screen the patterns look at.
  pub fn scan_lines(&self) -> usize {
    self.scan_lines
  }

  /// Each pattern as written in the config, and whether it matches one of
  /// these lines. This is what `kevin dump` prints for tuning.
  pub fn report(&self, lines: &[String]) -> Vec<(String, bool)> {
    self
      .list
      .iter()
      .map(|re| {
        let hit = lines.iter().any(|line| re.is_match(line));
        (re.as_str().to_string(), hit)
      })
      .collect()
  }

  pub fn matches_lines(&self, lines: &[String]) -> bool {
    lines
      .iter()
      .any(|line| self.list.iter().any(|re| re.is_match(line)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const TIMING: Timing = Timing {
    quiet_after: Duration::from_secs(20),
    waiting_after: Duration::from_secs(3),
  };

  fn s(secs: u64) -> Duration {
    Duration::from_secs(secs)
  }

  #[test]
  fn starts_working_on_first_output() {
    let mut t = Tracker::new(s(0));
    assert_eq!(t.state(), State::Starting);
    t.on_tick(s(60), TIMING, false, || true);
    assert_eq!(
      t.state(),
      State::Starting,
      "silence before any output is still starting"
    );
    t.on_output(s(61));
    assert_eq!(t.state(), State::Working);
    assert_eq!(t.last_change(), s(61));
  }

  #[test]
  fn goes_quiet_and_comes_back() {
    let mut t = Tracker::new(s(0));
    t.on_output(s(1));
    t.on_tick(s(20), TIMING, false, || false);
    assert_eq!(t.state(), State::Working);
    t.on_tick(s(21), TIMING, false, || false);
    assert_eq!(t.state(), State::Quiet);
    t.on_screen_change(s(30));
    assert_eq!(t.state(), State::Working);
    assert_eq!(t.last_change(), s(30));
  }

  #[test]
  fn needs_input_without_waiting_for_quiet() {
    let mut t = Tracker::new(s(0));
    t.on_output(s(1));
    t.on_screen_change(s(10));
    // Not yet: the screen has only been still for two seconds.
    t.on_tick(s(12), TIMING, false, || {
      panic!("patterns must not be tried this early")
    });
    assert_eq!(t.state(), State::Working);
    t.on_tick(s(13), TIMING, false, || true);
    assert_eq!(t.state(), State::NeedsInput);
    assert_eq!(
      t.waiting_since(),
      Some(s(10)),
      "waiting counts from the last screen change"
    );
    // Answered: the screen changes.
    t.on_screen_change(s(40));
    assert_eq!(t.state(), State::Working);
    assert_eq!(t.waiting_since(), None);
  }

  #[test]
  fn quiet_becomes_needs_input_when_a_pattern_matches() {
    let mut t = Tracker::new(s(0));
    t.on_output(s(1));
    t.on_tick(s(30), TIMING, false, || false);
    assert_eq!(t.state(), State::Quiet);
    t.on_tick(s(31), TIMING, false, || true);
    assert_eq!(t.state(), State::NeedsInput);
    // Quiet without a pattern stays quiet: silence is not a claim of waiting.
    let mut t = Tracker::new(s(0));
    t.on_output(s(1));
    t.on_tick(s(500), TIMING, false, || false);
    assert_eq!(t.state(), State::Quiet);
  }

  #[test]
  fn findings_arriving_while_waiting() {
    let mut t = Tracker::new(s(0));
    t.on_output(s(1));
    t.on_tick(s(10), TIMING, false, || true);
    assert_eq!(t.state(), State::NeedsInput);
    t.on_findings();
    assert_eq!(t.state(), State::Done);
    assert_eq!(t.waiting_since(), None);
    // Output after done does not undo it.
    t.on_screen_change(s(11));
    t.on_tick(s(100), TIMING, false, || true);
    assert_eq!(t.state(), State::Done);
    t.on_exit(true);
    assert_eq!(t.state(), State::Closed);
  }

  #[test]
  fn a_done_agent_given_more_work_can_stop_at_a_question() {
    let mut t = Tracker::new(s(0));
    t.on_output(s(1));
    t.on_findings();
    // Nobody typed into it: a prompt that looks like a question is left alone.
    t.on_tick(s(60), TIMING, false, || true);
    assert_eq!(t.state(), State::Done);

    t.on_screen_change(s(70));
    t.on_tick(s(71), TIMING, true, || true);
    assert_eq!(t.state(), State::Done, "the screen has only just changed");
    t.on_tick(s(80), TIMING, true, || false);
    assert_eq!(t.state(), State::Done, "still, but not at a question");
    t.on_tick(s(81), TIMING, true, || true);
    assert_eq!(t.state(), State::NeedsInput);
    assert_eq!(t.waiting_since(), Some(s(70)));

    // The answer moves the screen on. Its findings are still there.
    t.on_screen_change(s(90));
    assert_eq!(t.state(), State::Working);
    t.on_findings();
    assert_eq!(t.state(), State::Done);
  }

  #[test]
  fn exit_without_findings() {
    for prepare in [0, 1, 2, 3] {
      let mut t = Tracker::new(s(0));
      if prepare >= 1 {
        t.on_output(s(1));
      }
      if prepare == 2 {
        t.on_tick(s(30), TIMING, false, || false);
        assert_eq!(t.state(), State::Quiet);
      }
      if prepare == 3 {
        t.on_tick(s(30), TIMING, false, || true);
        assert_eq!(t.state(), State::NeedsInput);
      }
      t.on_exit(false);
      assert_eq!(t.state(), State::Exited);
      // Final states do not move.
      t.on_screen_change(s(40));
      t.on_findings();
      t.on_exit(true);
      assert_eq!(t.state(), State::Exited);
    }
  }

  #[test]
  fn exit_right_after_writing_findings_counts_as_done() {
    let mut t = Tracker::new(s(0));
    t.on_output(s(1));
    t.on_exit(true);
    assert_eq!(t.state(), State::Closed);
  }

  #[test]
  fn failed_start() {
    let mut t = Tracker::new(s(0));
    t.on_failed();
    assert_eq!(t.state(), State::Failed);
    assert!(t.state().is_final());
    assert!(!t.state().is_running());
  }

  #[test]
  fn words_and_names() {
    assert_eq!(State::NeedsInput.as_str(), "needs_input");
    assert_eq!(State::NeedsInput.word(), "needs input");
    assert_eq!(State::Closed.word(), "done");
    assert_eq!(
      serde_json::to_string(&State::NeedsInput).unwrap(),
      "\"needs_input\""
    );
    let glyphs: std::collections::HashSet<&str> = [
      State::Working,
      State::Quiet,
      State::NeedsInput,
      State::Done,
      State::Exited,
    ]
    .iter()
    .map(|s| s.glyph())
    .collect();
    assert_eq!(glyphs.len(), 5, "each kind of state has its own glyph");
  }

  #[test]
  fn patterns_look_at_the_last_lines_only() {
    let p = Patterns::new(
      &[r"\? waiting for input".to_string(), r"\(y/n\)".to_string()],
      2,
    )
    .unwrap();
    let mut screen = Screen::new(10, 40, 0);
    screen.feed(b"? waiting for input\r\nline 2\r\nline 3\r\n");
    assert!(
      !p.matches(&screen),
      "the marker has scrolled out of the scanned lines"
    );
    screen.feed(b"Proceed? (y/n)\r\n");
    assert!(p.matches(&screen));
    assert!(!Patterns::new(&[], 6).unwrap().matches(&screen));
    assert!(Patterns::new(&["(".to_string()], 6).is_err());
  }
}
