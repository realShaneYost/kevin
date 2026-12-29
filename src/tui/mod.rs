//! The terminal UI: setting the terminal up and putting it back, the keys,
//! and building what the dashboard shows from the manager's state.

pub mod dashboard;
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
use crate::manager::{Event, Manager, findings};
use crate::paths;
use crate::tui::dashboard::{Detail, Modal, Row, View};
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

pub struct Tui {
  terminal: Terminal<CrosstermBackend<Stdout>>,
  theme: Theme,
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
  pub fn start(events: Sender<Event>, _config: &Config) -> Result<Tui> {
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
      theme: Theme::from_env(),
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
    let view = self.view(manager);
    let theme = self.theme;
    self
      .terminal
      .draw(|frame| dashboard::render(&view, &theme, frame.buffer_mut()))
      .context("cannot draw")?;
    Ok(())
  }

  /// The agents in display order: those that need input first, the rest in
  /// spawn order.
  fn order(manager: &Manager) -> Vec<&Agent> {
    let agents = &manager.registry.agents;
    let waiting = agents.iter().filter(|a| a.state() == State::NeedsInput);
    let others = agents.iter().filter(|a| a.state() != State::NeedsInput);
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
      Dialog::ConfirmQuit { running } => Modal::Confirm {
        title: "Quit kevin".to_string(),
        lines: vec![
          format!("{running} agent(s) still running. Quitting closes them."),
          String::new(),
          "y quit    n stay".to_string(),
        ],
      },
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
    }
  }

  pub fn on_event(&mut self, event: TermEvent, manager: &mut Manager) {
    match event {
      TermEvent::Resize(cols, rows) => {
        self.size = (cols, rows);
        let (rows, cols) = self.agent_size();
        manager.set_agent_size(rows, cols);
      }
      TermEvent::Paste(text) => {
        if let Some(Dialog::NewAgent { text: typed }) = &mut self.dialog {
          typed.push_str(&text.replace(['\r', '\n'], " "));
        }
      }
      TermEvent::Key(key) if key.kind != KeyEventKind::Release => {
        self.notice = None;
        if self.dialog.is_some() {
          self.on_dialog_key(key, manager);
        } else {
          self.on_dashboard_key(key, manager);
        }
      }
      _ => {}
    }
  }

  fn move_selection(&mut self, manager: &Manager, step: isize) {
    self.settle_selection(manager);
    let order = Tui::order(manager);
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
          self.dialog = Some(Dialog::ConfirmQuit { running });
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
            self.selected = Some(agent.id);
            self.notice =
              Some("Attaching to an agent arrives in phase 3. The digit selected it.".to_string());
          }
          None => self.notice = Some(format!("There is no agent {number}.")),
        }
      }
      KeyCode::Enter => self.notice = Some("Attaching to an agent arrives in phase 3.".to_string()),
      KeyCode::Char('t') => {
        self.notice = Some("The telemetry view arrives in phase 3.".to_string())
      }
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
          self.notice = manager.close_agent(&name).ok();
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
