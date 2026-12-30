//! The terminal UI: setting the terminal up and putting it back, the keys,
//! and building what the dashboard shows from the manager's state.

pub mod attached;
pub mod canvas;
pub mod dashboard;
pub mod encode;
pub mod telemetry;
pub mod text;
pub mod theme;

use std::io::{IsTerminal, Stdout, stdout};
use std::sync::mpsc::Sender;

use crossterm::event::{
  DisableBracketedPaste, EnableBracketedPaste, Event as TermEvent, KeyCode, KeyEvent, KeyEventKind,
  KeyModifiers,
};
use crossterm::terminal::{
  EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui_core::terminal::Terminal;
use ratatui_crossterm::CrosstermBackend;

use crate::config::Config;
use crate::error::{Context, Result};
use crate::fail;
use crate::manager::agent::Agent;
use crate::manager::status::State;
use crate::manager::telemetry::{FINE_BUCKETS, TEN_MINUTES, Window};
use crate::manager::{Event, Manager, findings};
use crate::paths;
use crate::tui::attached::Chip;
use crate::tui::dashboard::{Detail, Modal, Row, View};
use crate::tui::telemetry::{Sort, TableRow};
use crate::tui::theme::Theme;

/// The most a findings file may be for the overlay.
const OVERLAY_MAX_BYTES: usize = 256 * 1024;

enum Dialog {
  ConfirmClose {
    id: u64,
    name: String,
  },
  ConfirmQuit {
    running: usize,
    /// How many of them were given more work after their findings.
    follow_ups: usize,
  },
  NewAgent {
    text: String,
  },
  Findings {
    title: String,
    lines: Vec<String>,
    offset: usize,
  },
}

/// Which of the views is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
  Dashboard,
  /// The agent with this id fills the pane and gets the keys.
  Attached(u64),
  Telemetry,
}

pub struct Tui {
  terminal: Terminal<CrosstermBackend<Stdout>>,
  theme: Theme,
  mode: Mode,
  /// The byte the detach key sends, and the key as the config names it.
  detach: u8,
  detach_key: String,
  /// The agent the user detached from with their last key. Pressing the
  /// detach key again goes back and sends that agent the key itself (D8).
  just_detached: Option<u64>,
  /// The telemetry view's row order and the time its charts cover.
  sort: Sort,
  window: Window,
  /// The selected agent's id. The selection follows the agent, not the row (D7).
  selected: Option<u64>,
  dialog: Option<Dialog>,
  notice: Option<String>,
  size: (u16, u16),
}

fn restore_terminal() {
  let _ = disable_raw_mode();
  let _ = crossterm::execute!(
    stdout(),
    DisableBracketedPaste,
    LeaveAlternateScreen,
    crossterm::cursor::Show
  );
}

impl Tui {
  /// Takes over the terminal and starts the thread that reads its input.
  pub fn start(events: Sender<Event>, config: &Config) -> Result<Tui> {
    let detach = match encode::detach_byte(&config.ui.detach_key) {
      Ok(byte) => byte,
      Err(problem) => fail!("ui.detach_key: {problem}"),
    };
    if !stdout().is_terminal() || !std::io::stdin().is_terminal() {
      fail!("kevin needs a terminal to draw in. Run it in a terminal pane, or use --headless.");
    }
    let size = crossterm::terminal::size().context("cannot read the terminal size")?;
    enable_raw_mode().context("cannot switch the terminal to raw mode")?;
    crossterm::execute!(stdout(), EnterAlternateScreen, EnableBracketedPaste)
      .context("cannot set up the terminal")?;
    // A panic must not leave the terminal in raw mode on the alternate screen.
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
      restore_terminal();
      earlier(info);
    }));
    let terminal =
      Terminal::new(CrosstermBackend::new(stdout())).context("cannot start drawing")?;

    std::thread::spawn(move || {
      while let Ok(event) = crossterm::event::read() {
        if events.send(Event::Term(event)).is_err() {
          return;
        }
      }
    });
    Ok(Tui {
      terminal,
      theme: Theme::for_terminal(config.ui.truecolor),
      mode: Mode::Dashboard,
      detach,
      detach_key: config.ui.detach_key.trim().to_ascii_lowercase(),
      just_detached: None,
      sort: Sort::default(),
      window: Window::default(),
      selected: None,
      dialog: None,
      notice: None,
      size,
    })
  }

  /// Shows a line in place of the key hints until the next key.
  pub fn set_notice(&mut self, text: String) {
    self.notice = Some(text);
  }

  /// (rows, cols) an agent's terminal gets: the pane minus the two bars of
  /// the attached view, so nothing jumps when the user attaches.
  pub fn agent_size(&self) -> (u16, u16) {
    agent_size_for(self.size.0, self.size.1)
  }

  pub fn draw(&mut self, manager: &Manager) -> Result<()> {
    // A shutdown is shown on the dashboard, where the agents' states are.
    if manager.shutting_down() {
      self.mode = Mode::Dashboard;
    }
    let theme = self.theme;
    if let Mode::Attached(id) = self.mode {
      match manager.registry.by_id(id) {
        Some(agent) => {
          let view = self.attached_view(manager, agent);
          self
            .terminal
            .draw(|frame| {
              if let Some(cursor) = attached::render(&view, &theme, frame.buffer_mut()) {
                frame.set_cursor_position(cursor);
              }
            })
            .context("cannot draw")?;
          return Ok(());
        }
        None => self.mode = Mode::Dashboard,
      }
    }
    if self.mode == Mode::Telemetry {
      let view = self.telemetry_view(manager);
      self
        .terminal
        .draw(|frame| telemetry::render(&view, &theme, frame.buffer_mut()))
        .context("cannot draw")?;
      return Ok(());
    }
    let view = self.view(manager);
    self
      .terminal
      .draw(|frame| dashboard::render(&view, &theme, frame.buffer_mut()))
      .context("cannot draw")?;
    Ok(())
  }

  /// The agents in the telemetry table's order.
  fn telemetry_order(sort: Sort, manager: &Manager) -> Vec<&Agent> {
    let mut agents: Vec<&Agent> = match sort {
      // The same order as the dashboard's list.
      Sort::Waiting => return Tui::order(manager),
      _ => manager.registry.agents.iter().collect(),
    };
    match sort {
      Sort::Waiting => {}
      Sort::State => {
        let rank = |state: State| match state {
          State::NeedsInput => 0,
          State::Working => 1,
          State::Quiet => 2,
          State::Starting => 3,
          State::Done => 4,
          State::Closed => 5,
          State::Exited => 6,
          State::Failed => 7,
        };
        agents.sort_by_key(|a| (rank(a.state()), a.number));
      }
      Sort::Name => agents.sort_by(|a, b| a.name.cmp(&b.name)),
      // The busiest first. Agents without a figure come last.
      Sort::Cpu => agents.sort_by_cached_key(|a| {
        let cpu = a.telemetry.stats().cpu;
        (std::cmp::Reverse(cpu.map(|c| (c * 10.0) as i64)), a.number)
      }),
    }
    agents
  }

  fn telemetry_view(&mut self, manager: &Manager) -> telemetry::View {
    let now = manager.now();
    let order = Tui::telemetry_order(self.sort, manager);
    if !order.iter().any(|a| Some(a.id) == self.selected) {
      self.selected = order.first().map(|a| a.id);
    }
    let rows = order
      .iter()
      .map(|a| TableRow {
        name: a.name.clone(),
        state: a.state(),
        alive: a.alive(),
        ended_clock: a.ended_clock.clone(),
        last_output_secs: a.last_output_secs(now),
        waiting_secs: a.waiting_secs(now),
        findings_file: a
          .findings_abs
          .file_name()
          .map(|n| n.to_string_lossy().into_owned())
          .unwrap_or_default(),
        stats: a.telemetry.stats(),
        series: a.telemetry.series(Window::TenMinutes),
      })
      .collect();
    let selected = order.iter().position(|a| Some(a.id) == self.selected);
    let detail = selected.map(|i| order[i]).map(|a| {
      let series = a.telemetry.series(self.window);
      // The charts end now, or at the moment the agent ended.
      let since_end = a
        .ended
        .map_or(0, |ended| now.saturating_sub(ended).as_secs());
      // A full window, in values and in seconds. "Since start" is as long
      // as the agent has run.
      let (slots, span) = match self.window {
        Window::TenMinutes => (TEN_MINUTES, 600),
        Window::Hour => (FINE_BUCKETS, 3600),
        Window::SinceStart => (series.rate.len(), series.secs),
      };
      telemetry::Detail {
        name: a.name.clone(),
        alive: a.alive(),
        window: self.window,
        slots,
        from_clock: paths::clock_hm_ago(since_end + span),
        to_clock: a.ended_clock.clone().unwrap_or("now".to_string()),
        series,
        stats: a.telemetry.stats(),
        running_secs: a.running_secs(now),
        last_output_secs: a.last_output_secs(now),
        waiting_secs: a.waiting_secs(now),
        pid: a.pid,
      }
    });
    let running = manager.registry.agents.iter().filter(|a| a.alive());
    telemetry::View {
      rows,
      selected,
      sort: self.sort,
      detail,
      machine: manager.machine,
      agent_processes: running.map(|a| 1 + a.telemetry.stats().children).sum(),
      shim_up_secs: manager
        .shim
        .since
        .map(|since| now.saturating_sub(since).as_secs()),
      shim_calls: manager.shim.calls,
      notice: self.notice.clone(),
    }
  }

  fn attached_view<'a>(&self, manager: &'a Manager, agent: &'a Agent) -> attached::View<'a> {
    let mut chips: Vec<Chip> = manager
      .registry
      .agents
      .iter()
      .map(|a| Chip {
        number: a.number,
        name: a.name.clone(),
        state: a.state(),
        current: a.id == agent.id,
      })
      .collect();
    chips.sort_by_key(|chip| chip.number);
    let (screen, after) = agent.screen.shown(!agent.alive());
    attached::View {
      detach_key: self.detach_key.clone(),
      name: agent.name.clone(),
      state: agent.state(),
      alive: agent.alive(),
      note: agent.note.clone(),
      running_secs: agent.running_secs(manager.now()),
      chips,
      screen,
      after,
    }
  }

  /// Fills the pane with one agent. It gets the pane's size at once, in case
  /// a resize of all agents is still waiting for the size to hold still.
  fn attach(&mut self, id: u64, manager: &mut Manager) {
    self.selected = Some(id);
    self.mode = Mode::Attached(id);
    self.notice = None;
    manager.resize_now(id);
  }

  fn too_small(&self) -> bool {
    canvas::too_small(self.size.0, self.size.1)
  }

  /// The agents in display order: those that need input first, then the
  /// rest. Within both, the newest comes first.
  fn order(manager: &Manager) -> Vec<&Agent> {
    let newest_first = || manager.registry.agents.iter().rev();
    let waiting = newest_first().filter(|a| a.state() == State::NeedsInput);
    let others = newest_first().filter(|a| a.state() != State::NeedsInput);
    waiting.chain(others).collect()
  }

  /// Keeps the selection on an agent that exists.
  fn settle_selection(&mut self, manager: &Manager) {
    let order = Tui::order(manager);
    if !order.iter().any(|a| Some(a.id) == self.selected) {
      self.selected = order.first().map(|a| a.id);
    }
  }

  fn view(&mut self, manager: &Manager) -> View {
    self.settle_selection(manager);
    let now = manager.now();
    let order = Tui::order(manager);
    let rows = order
      .iter()
      .map(|a| Row {
        number: a.number,
        name: a.name.clone(),
        state: a.state(),
        running_secs: a.running_secs(now),
        task_line: a
          .task
          .lines()
          .map(str::trim)
          .find(|l| !l.is_empty())
          .unwrap_or("")
          .to_string(),
      })
      .collect();
    let selected = order.iter().position(|a| Some(a.id) == self.selected);
    let detail = selected.map(|i| order[i]).map(|a| Detail {
      name: a.name.clone(),
      state: a.state(),
      alive: a.alive(),
      running_secs: a.running_secs(now),
      task: a.task.clone(),
      started_clock: a.started_clock.clone(),
      pid: a.pid,
      cwd: paths::display_tilde(&a.cwd),
      claims: a.claims.clone(),
      note: a.note.clone(),
      last_output_secs: a.last_output_secs(now),
      waiting_secs: a.waiting_secs(now),
      stats: a.telemetry.stats(),
      rate: a.telemetry.series(Window::TenMinutes).rate,
      screen: a
        .shown_lines()
        .into_iter()
        .map(|l| {
          let hit = manager.patterns.matches_lines(std::slice::from_ref(&l));
          (l, hit)
        })
        .collect(),
    });
    let modal = self.dialog.as_ref().map(|dialog| match dialog {
      Dialog::ConfirmClose { name, .. } => Modal::Confirm {
        title: "Close agent".to_string(),
        lines: vec![
          format!("{name} has not finished. Close it anyway?"),
          String::new(),
          "y close    n keep it running".to_string(),
        ],
      },
      Dialog::ConfirmQuit {
        running,
        follow_ups,
      } => {
        let mut lines = vec![format!(
          "{running} agent(s) still running. Quitting closes them."
        )];
        if *follow_ups > 0 {
          lines.push(format!(
            "{follow_ups} got more work after the findings. Quitting does not update"
          ));
          lines.push("their findings files. Closing them with x does.".to_string());
        }
        lines.push(String::new());
        lines.push("y quit    n stay".to_string());
        Modal::Confirm {
          title: "Quit kevin".to_string(),
          lines,
        }
      }
      Dialog::NewAgent { text } => Modal::Input {
        title: "New agent".to_string(),
        text: text.clone(),
        hint: "Type the task. enter starts the agent, esc cancels.".to_string(),
      },
      Dialog::Findings {
        title,
        lines,
        offset,
      } => Modal::Pager {
        title: title.clone(),
        lines: lines.clone(),
        offset: *offset,
      },
    });
    View {
      vault: paths::display_tilde(&manager.loaded.launch_dir),
      rows,
      selected,
      findings_dir: format!("{}/", paths::display_tilde(&manager.loaded.findings_dir())),
      findings: manager.findings.clone(),
      detail,
      shim_up_secs: manager
        .shim
        .since
        .map(|since| now.saturating_sub(since).as_secs()),
      shim_calls: manager.shim.calls,
      socket: paths::display_tilde(&manager.loaded.socket_path()),
      notice: self.notice.clone(),
      closing: manager.shutting_down(),
      modal,
      spent: manager.spent(),
    }
  }

  pub fn on_event(&mut self, event: TermEvent, manager: &mut Manager) {
    match event {
      TermEvent::Resize(cols, rows) => {
        self.size = (cols, rows);
        // A pane too small to show an agent leaves the agents as they are.
        if self.too_small() {
          return;
        }
        let (rows, cols) = self.agent_size();
        manager.set_agent_size(rows, cols);
        // The agent on screen follows at once. The others follow when the
        // size has held still.
        if let Mode::Attached(id) = self.mode {
          manager.resize_now(id);
        }
      }
      TermEvent::Paste(text) => {
        if let Mode::Attached(id) = self.mode {
          if !self.too_small()
            && let Some(agent) = manager.registry.by_id_mut(id)
          {
            let pasted = encode::paste(&text, agent.screen.bracketed_paste());
            agent.type_in(&pasted);
          }
        } else if let Some(Dialog::NewAgent { text: typed }) = &mut self.dialog {
          typed.push_str(&text.replace(['\r', '\n'], " "));
        }
      }
      TermEvent::Key(key) if key.kind != KeyEventKind::Release => {
        if let Mode::Attached(id) = self.mode {
          self.on_attached_key(key, id, manager);
          return;
        }
        self.notice = None;
        if self.mode == Mode::Telemetry {
          self.on_telemetry_key(key, manager);
          return;
        }
        if self.dialog.is_some() {
          self.on_dialog_key(key, manager);
          return;
        }
        // D8: the detach key straight after detaching goes back to that
        // agent and types the key itself into it.
        let back_to = self.just_detached.take();
        if encode::key(&key, false) == [self.detach] {
          match back_to.and_then(|id| manager.registry.by_id(id)) {
            Some(agent) if agent.alive() => {
              let id = agent.id;
              agent.write(&[self.detach]);
              self.attach(id, manager);
            }
            _ => {}
          }
          return;
        }
        self.on_dashboard_key(key, manager);
      }
      _ => {}
    }
  }

  /// A key while attached. Every key goes to the agent except the detach key.
  fn on_attached_key(&mut self, key: KeyEvent, id: u64, manager: &mut Manager) {
    let Some(agent) = manager.registry.by_id_mut(id) else {
      self.mode = Mode::Dashboard;
      return;
    };
    let bytes = encode::key(&key, agent.screen.application_cursor());
    if bytes == [self.detach] {
      self.mode = Mode::Dashboard;
      self.just_detached = Some(id);
      return;
    }
    // Nothing is typed into a screen the user cannot see.
    if self.too_small() || bytes.is_empty() {
      return;
    }
    // A finished agent is read only: nothing is passed on.
    agent.type_in(&bytes);
  }

  /// The keys of the telemetry view (spec section 13.4).
  fn on_telemetry_key(&mut self, key: KeyEvent, manager: &mut Manager) {
    self.settle_selection(manager);
    match key.code {
      KeyCode::Esc => self.mode = Mode::Dashboard,
      KeyCode::Up | KeyCode::Char('k') => self.move_selection(manager, -1),
      KeyCode::Down | KeyCode::Char('j') => self.move_selection(manager, 1),
      KeyCode::Enter => match self.selected {
        Some(id) => self.attach(id, manager),
        None => self.notice = Some("No agent selected.".to_string()),
      },
      KeyCode::Char('s') => self.sort = self.sort.next(),
      KeyCode::Char('w') => self.window = self.window.next(),
      _ => {}
    }
  }

  fn move_selection(&mut self, manager: &Manager, step: isize) {
    self.settle_selection(manager);
    let order = match self.mode {
      Mode::Telemetry => Tui::telemetry_order(self.sort, manager),
      _ => Tui::order(manager),
    };
    if let Some(at) = order.iter().position(|a| Some(a.id) == self.selected) {
      let next = (at as isize + step).clamp(0, order.len() as isize - 1) as usize;
      self.selected = Some(order[next].id);
    }
  }

  fn on_dashboard_key(&mut self, key: KeyEvent, manager: &mut Manager) {
    self.settle_selection(manager);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let selected = self.selected.and_then(|id| manager.registry.by_id(id));
    match key.code {
      // C12: in raw mode ctrl-c is only a key, and people press it to quit.
      KeyCode::Char('q') | KeyCode::Char('c') if key.code == KeyCode::Char('q') || ctrl => {
        let running = manager.registry.agents.iter().filter(|a| a.alive()).count();
        if manager.shutting_down() {
          manager.kill_all();
        } else if running > 0 {
          self.dialog = Some(Dialog::ConfirmQuit {
            running,
            follow_ups: manager.follow_ups(),
          });
        } else {
          manager.begin_shutdown(None);
        }
      }
      KeyCode::Up | KeyCode::Char('k') => self.move_selection(manager, -1),
      KeyCode::Down | KeyCode::Char('j') => self.move_selection(manager, 1),
      KeyCode::Char(digit @ '1'..='9') => {
        let number = digit as usize - '0' as usize;
        match manager.registry.agents.iter().find(|a| a.number == number) {
          Some(agent) => {
            let id = agent.id;
            self.attach(id, manager);
          }
          None => self.notice = Some(format!("There is no agent {number}.")),
        }
      }
      KeyCode::Enter => match selected {
        Some(agent) => {
          let id = agent.id;
          self.attach(id, manager);
        }
        None => self.notice = Some("No agent selected.".to_string()),
      },
      KeyCode::Char('t') => self.mode = Mode::Telemetry,
      KeyCode::Char('n') => {
        self.dialog = Some(Dialog::NewAgent {
          text: String::new(),
        })
      }
      KeyCode::Char('x') => match selected {
        None => self.notice = Some("No agent selected.".to_string()),
        Some(agent) if !agent.alive() => {
          self.notice = Some(format!(
            "{} has already ended. d removes its row.",
            agent.name
          ))
        }
        Some(agent) if agent.state() == State::Done => {
          let name = agent.name.clone();
          let (Ok(said) | Err(said)) = manager.close_agent(&name);
          self.notice = Some(said);
        }
        Some(agent) => {
          self.dialog = Some(Dialog::ConfirmClose {
            id: agent.id,
            name: agent.name.clone(),
          })
        }
      },
      KeyCode::Char('d') => match selected {
        None => self.notice = Some("No agent selected.".to_string()),
        Some(agent) if agent.alive() => {
          self.notice = Some(format!(
            "{} is still running. x closes it first.",
            agent.name
          ))
        }
        Some(agent) => {
          let (id, name) = (agent.id, agent.name.clone());
          // Keep the selection near where it was.
          let order: Vec<u64> = Tui::order(manager).iter().map(|a| a.id).collect();
          let at = order.iter().position(|other| *other == id).unwrap_or(0);
          let next = order
            .get(at + 1)
            .or(at.checked_sub(1).and_then(|i| order.get(i)))
            .copied();
          if manager.dismiss(id) {
            self.selected = next;
          } else {
            self.notice = Some(format!(
              "{name} left processes behind that are still being stopped. Try again in a moment."
            ));
          }
        }
      },
      KeyCode::Char('f') => match selected {
        None => self.notice = Some("No agent selected.".to_string()),
        Some(agent) => match findings::read_capped(&agent.findings_abs, OVERLAY_MAX_BYTES) {
          Ok((text, cut)) => {
            let (width, _) = dashboard::pager_text_size(self.size.0, self.size.1);
            let mut lines = dashboard::pager_lines(&text, width);
            if cut {
              lines.push(String::new());
              lines.push("(the file is longer than what is shown here)".to_string());
            }
            self.dialog = Some(Dialog::Findings {
              title: agent.findings_rel.clone(),
              lines,
              offset: 0,
            });
          }
          Err(_) => {
            self.notice = Some(format!(
              "{} has not written its findings file yet.",
              agent.name
            ))
          }
        },
      },
      _ => {}
    }
  }

  fn on_dialog_key(&mut self, key: KeyEvent, manager: &mut Manager) {
    let size = self.size;
    let Some(dialog) = &mut self.dialog else {
      return;
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let cancel = key.code == KeyCode::Esc || (ctrl && key.code == KeyCode::Char('c'));
    match dialog {
      Dialog::ConfirmClose { id, .. } => {
        if key.code == KeyCode::Char('y') {
          let name = manager.registry.by_id(*id).map(|a| a.name.clone());
          self.notice = name.and_then(|name| manager.close_agent(&name).ok());
          self.dialog = None;
        } else if cancel || key.code == KeyCode::Char('n') {
          self.dialog = None;
        }
      }
      Dialog::ConfirmQuit { .. } => {
        if key.code == KeyCode::Char('y') {
          manager.begin_shutdown(None);
          self.dialog = None;
        } else if cancel || key.code == KeyCode::Char('n') {
          self.dialog = None;
        }
      }
      Dialog::NewAgent { text } => match key.code {
        _ if cancel => self.dialog = None,
        KeyCode::Enter => {
          let task = std::mem::take(text);
          self.dialog = None;
          if task.trim().is_empty() {
            return;
          }
          match manager.spawn(None, &task, &[]) {
            Ok((id, _)) => {
              self.selected = Some(id);
              let name = manager
                .registry
                .by_id(id)
                .map(|a| a.name.clone())
                .unwrap_or_default();
              self.notice = Some(format!("Started agent {name}."));
            }
            Err(reason) => self.notice = Some(reason),
          }
        }
        KeyCode::Backspace => {
          text.pop();
        }
        KeyCode::Char(c) if !ctrl => text.push(c),
        _ => {}
      },
      Dialog::Findings { lines, offset, .. } => {
        let (_, rows) = dashboard::pager_text_size(size.0, size.1);
        let last = lines.len().saturating_sub(rows);
        match key.code {
          _ if cancel => self.dialog = None,
          KeyCode::Char('q') | KeyCode::Char('f') => self.dialog = None,
          KeyCode::Up | KeyCode::Char('k') => *offset = offset.saturating_sub(1),
          KeyCode::Down | KeyCode::Char('j') => *offset = (*offset + 1).min(last),
          KeyCode::PageUp => *offset = offset.saturating_sub(rows),
          KeyCode::PageDown | KeyCode::Char(' ') => *offset = (*offset + rows).min(last),
          KeyCode::Home | KeyCode::Char('g') => *offset = 0,
          KeyCode::End | KeyCode::Char('G') => *offset = last,
          _ => {}
        }
      }
    }
  }
}

impl Drop for Tui {
  fn drop(&mut self) {
    restore_terminal();
  }
}

/// (rows, cols) for an agent's terminal in a pane of this size.
pub fn agent_size_for(cols: u16, rows: u16) -> (u16, u16) {
  (rows.saturating_sub(2).max(5), cols.max(20))
}
