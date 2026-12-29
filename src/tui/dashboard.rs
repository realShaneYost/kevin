//! The dashboard (spec section 13.1): drawn from plain data, so the same
//! code paints the real screen and the snapshots in the tests.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::text::Line;
use ratatui_core::widgets::Widget;
use ratatui_widgets::block::Block;
use ratatui_widgets::borders::BorderType;

use crate::manager::findings::Item;
use crate::manager::status::State;
use crate::paths::clock_span;
use crate::tui::text::{clean, fit, rough_span, width, wrap};
use crate::tui::theme::Theme;

pub const MIN_COLS: u16 = 100;
pub const MIN_ROWS: u16 = 28;
/// Under this width the Findings box is dropped.
const WIDE_COLS: u16 = 140;

/// One row of the Agents list.
#[derive(Debug, Clone)]
pub struct Row {
  pub number: usize,
  pub name: String,
  pub state: State,
  pub running_secs: u64,
  /// The task's first line.
  pub task_line: String,
}

/// The selected agent.
#[derive(Debug, Clone)]
pub struct Detail {
  pub name: String,
  pub state: State,
  pub alive: bool,
  pub running_secs: u64,
  pub task: String,
  pub started_clock: String,
  pub pid: Option<u32>,
  pub cwd: String,
  pub claims: Vec<String>,
  pub note: Option<String>,
  pub last_output_secs: u64,
  pub waiting_secs: Option<u64>,
  /// The agent's Screen. The flag marks lines that match a waiting pattern.
  pub screen: Vec<(String, bool)>,
}

/// A box drawn over the dashboard.
#[derive(Debug, Clone)]
pub enum Modal {
  Confirm {
    title: String,
    lines: Vec<String>,
  },
  Input {
    title: String,
    text: String,
    hint: String,
  },
  Pager {
    title: String,
    lines: Vec<String>,
    offset: usize,
  },
}

/// Everything the dashboard shows.
#[derive(Debug, Clone, Default)]
pub struct View {
  pub vault: String,
  /// In display order.
  pub rows: Vec<Row>,
  /// An index into `rows`.
  pub selected: Option<usize>,
  pub findings_dir: String,
  pub findings: Vec<Item>,
  pub detail: Option<Detail>,
  /// Seconds since the MCP shim said hello, if one has.
  pub shim_up_secs: Option<u64>,
  pub shim_calls: u64,
  pub socket: String,
  /// Shown in place of the key hints until the next key.
  pub notice: Option<String>,
  pub closing: bool,
  pub modal: Option<Modal>,
}

/// A buffer with the theme, and writes that cannot leave the buffer.
struct Canvas<'a> {
  buf: &'a mut Buffer,
  theme: &'a Theme,
}

impl Canvas<'_> {
  /// Writes text at a position, cut to `max` cells. Returns the cells used.
  fn put(&mut self, x: u16, y: u16, text: &str, max: u16, style: Style) -> u16 {
    let area = *self.buf.area();
    if y >= area.bottom() || x >= area.right() || max == 0 {
      return 0;
    }
    let max = max.min(area.right() - x);
    let shown = fit(text, max as usize);
    self.buf.set_stringn(x, y, &shown, max as usize, style);
    width(&shown) as u16
  }

  /// Writes text so that it ends at `right` (exclusive).
  fn put_right(&mut self, right: u16, y: u16, text: &str, style: Style) -> u16 {
    let w = width(text) as u16;
    let x = right.saturating_sub(w);
    self.put(x, y, text, w, style);
    x
  }

  fn fill(&mut self, area: Rect, color: Color) {
    let area = area.intersection(*self.buf.area());
    for y in area.top()..area.bottom() {
      for x in area.left()..area.right() {
        if let Some(cell) = self.buf.cell_mut((x, y)) {
          cell.reset();
          cell.set_style(Style::new().fg(self.theme.text).bg(color));
        }
      }
    }
  }

  /// Draws a titled box and returns the area inside it, one cell in from the border.
  fn panel(&mut self, area: Rect, title: &str) -> Rect {
    if area.width < 4 || area.height < 2 {
      return Rect::default();
    }
    Block::bordered()
      .border_type(BorderType::Rounded)
      .border_style(Style::new().fg(self.theme.border))
      .title(Line::styled(
        format!(" {title} "),
        Style::new().fg(self.theme.title),
      ))
      .render(area, self.buf);
    Rect::new(area.x + 2, area.y + 1, area.width - 4, area.height - 2)
  }

  fn dim(&self) -> Style {
    Style::new().fg(self.theme.dim)
  }

  fn text(&self) -> Style {
    Style::new().fg(self.theme.text)
  }

  fn bright(&self) -> Style {
    Style::new()
      .fg(self.theme.bright)
      .add_modifier(Modifier::BOLD)
  }
}

/// Paints the whole dashboard into the buffer.
pub fn render(view: &View, theme: &Theme, buf: &mut Buffer) {
  let area = *buf.area();
  let mut c = Canvas { buf, theme };
  c.fill(area, theme.bg);
  if area.width < MIN_COLS || area.height < MIN_ROWS {
    let text = format!(
      "kevin: pane too small ({}x{}). It needs {MIN_COLS}x{MIN_ROWS}.",
      area.width, area.height
    );
    // Cut without an ellipsis, so even a few cells say what this is.
    c.buf.set_stringn(
      area.x,
      area.y,
      &text,
      area.width as usize,
      Style::new().fg(theme.warn),
    );
    return;
  }

  top_bar(&mut c, view, Rect::new(area.x, area.y, area.width, 1));
  let main = Rect::new(area.x, area.y + 1, area.width, area.height - 3);
  let left_width = (area.width * 36 / 100).clamp(42, 64);
  let left = Rect::new(main.x, main.y, left_width, main.height);
  let right = Rect::new(
    main.x + left_width,
    main.y,
    main.width - left_width,
    main.height,
  );

  let wanted = (view.rows.len() as u16 * 3 + 1).max(8);
  let agents_height = if area.width >= WIDE_COLS {
    wanted.min(left.height * 6 / 10)
  } else {
    left.height
  };
  agents(
    &mut c,
    view,
    Rect::new(left.x, left.y, left.width, agents_height),
  );
  if agents_height < left.height {
    findings(
      &mut c,
      view,
      Rect::new(
        left.x,
        left.y + agents_height,
        left.width,
        left.height - agents_height,
      ),
    );
  }

  let task_lines: u16 = if area.height >= 36 { 4 } else { 2 };
  let task_height = task_lines + 6;
  let telemetry_height = 5;
  task(
    &mut c,
    view,
    Rect::new(right.x, right.y, right.width, task_height),
    task_lines as usize,
  );
  telemetry(
    &mut c,
    view,
    Rect::new(
      right.x,
      right.y + task_height,
      right.width,
      telemetry_height,
    ),
  );
  let used = task_height + telemetry_height;
  last_output(
    &mut c,
    view,
    Rect::new(right.x, right.y + used, right.width, right.height - used),
  );

  status_line(
    &mut c,
    view,
    Rect::new(area.x, area.bottom() - 2, area.width, 1),
  );
  key_hints(
    &mut c,
    view,
    Rect::new(area.x, area.bottom() - 1, area.width, 1),
  );

  if let Some(modal) = &view.modal {
    draw_modal(&mut c, modal, area);
  }
}

fn top_bar(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  c.fill(area, theme.bar);
  let x = area.x + 1;
  let used = c.put(
    x,
    area.y,
    "kevin",
    5,
    Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
  );
  let used = used + 3 + c.put(x + used + 3, area.y, "vault ", 6, c.dim());
  c.put(x + used, area.y, &view.vault, area.width / 2, c.text());

  // Counts by state, right-aligned. `closed` counts as done, `failed` with `exited`.
  let count = |states: &[State]| {
    view
      .rows
      .iter()
      .filter(|r| states.contains(&r.state))
      .count()
  };
  let groups: [(&[State], State); 6] = [
    (&[State::Starting], State::Starting),
    (&[State::Working], State::Working),
    (&[State::Quiet], State::Quiet),
    (&[State::NeedsInput], State::NeedsInput),
    (&[State::Done, State::Closed], State::Done),
    (&[State::Exited, State::Failed], State::Exited),
  ];
  let mut right = area.right() - 1;
  if view.rows.is_empty() {
    c.put_right(right, area.y, "no agents", c.dim());
    return;
  }
  for (states, shown) in groups.iter().rev() {
    let n = count(states);
    if n == 0 {
      continue;
    }
    right = c.put_right(right, area.y, &format!(" {n} {}", shown.word()), c.text());
    right = c.put_right(
      right,
      area.y,
      shown.glyph(),
      Style::new().fg(theme.state(*shown)),
    );
    right = right.saturating_sub(3);
  }
}

fn agents(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  let inner = c.panel(area, &format!("Agents ({})", view.rows.len()));
  if view.rows.is_empty() {
    c.put(inner.x, inner.y, "No agents yet.", inner.width, c.text());
    c.put(
      inner.x,
      inner.y + 2,
      "Ask your main session to start one,",
      inner.width,
      c.dim(),
    );
    c.put(inner.x, inner.y + 3, "or press n.", inner.width, c.dim());
    return;
  }
  // Each row is two lines and a blank one.
  let visible = ((inner.height as usize + 1) / 3).max(1);
  let selected = view.selected.unwrap_or(0);
  let first = (selected + 1).saturating_sub(visible);
  for (slot, (index, row)) in view
    .rows
    .iter()
    .enumerate()
    .skip(first)
    .take(visible)
    .enumerate()
  {
    let y = inner.y + slot as u16 * 3;
    if y >= inner.bottom() {
      break;
    }
    let is_selected = view.selected == Some(index);
    if is_selected {
      c.fill(
        Rect::new(inner.x - 1, y, inner.width + 2, 2.min(inner.bottom() - y)),
        theme.selected,
      );
    }
    let state_style = Style::new().fg(theme.state(row.state));
    let time = clock_span(row.running_secs);
    let state_x = c.put_right(
      inner.right(),
      y,
      &format!("{}  {time:>7}", row.state.word()),
      state_style,
    );
    c.put_right(inner.right(), y, &format!("{time:>7}"), c.dim());

    let mut x = inner.x;
    x += c.put(x, y, row.state.glyph(), 1, state_style) + 1;
    x += c.put(x, y, &row.number.to_string(), 2, c.dim()) + 1;
    let room = state_x.saturating_sub(x + 2);
    let name_style = if is_selected {
      c.bright()
    } else {
      Style::new().fg(theme.bright)
    };
    c.put(x, y, &row.name, room, name_style);
    if y + 1 < inner.bottom() {
      c.put(
        x,
        y + 1,
        &clean(&row.task_line),
        inner.right().saturating_sub(x),
        c.text(),
      );
    }
  }
  let below = view.rows.len().saturating_sub(first + visible);
  if first > 0 || below > 0 {
    let note = match (first, below) {
      (0, b) => format!(" {b} more ↓ "),
      (a, 0) => format!(" {a} more ↑ "),
      (a, b) => format!(" {a} ↑ {b} ↓ "),
    };
    c.put_right(area.right() - 2, area.bottom() - 1, &note, c.dim());
  }
}

fn findings(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  let inner = c.panel(area, "Findings");
  if inner.height == 0 {
    return;
  }
  c.put(inner.x, inner.y, &view.findings_dir, inner.width, c.dim());
  let mut y = inner.y + 2;
  if view.findings.is_empty() && y < inner.bottom() {
    c.put(inner.x, y, "No findings files yet.", inner.width, c.dim());
  }
  for item in &view.findings {
    let summary = wrap(&clean(&item.summary), inner.width as usize, 2);
    if y + summary.len() as u16 > inner.bottom() {
      break;
    }
    let clock_x = c.put_right(inner.right(), y, &item.clock, c.dim());
    c.put(
      inner.x,
      y,
      &item.file_name,
      clock_x.saturating_sub(inner.x + 1),
      Style::new().fg(theme.good),
    );
    for (i, line) in summary.iter().enumerate() {
      c.put(inner.x, y + 1 + i as u16, line, inner.width, c.text());
    }
    y += summary.len() as u16 + 2;
  }
}

fn task(c: &mut Canvas<'_>, view: &View, area: Rect, max_lines: usize) {
  let theme = c.theme;
  let inner = c.panel(area, "Task");
  let Some(d) = &view.detail else {
    c.put(inner.x, inner.y, "No agent selected.", inner.width, c.dim());
    return;
  };
  let verb = if d.alive { "running" } else { "ran" };
  let time_x = c.put_right(
    inner.right(),
    inner.y,
    &format!("{verb} {}", clock_span(d.running_secs)),
    c.dim(),
  );
  let mut x = inner.x;
  x += c.put(
    x,
    inner.y,
    &d.name,
    time_x.saturating_sub(x + 2),
    c.bright(),
  ) + 3;
  let state = format!("{} {}", d.state.glyph(), d.state.word());
  x += c.put(
    x,
    inner.y,
    &state,
    time_x.saturating_sub(x + 1),
    Style::new().fg(theme.state(d.state)),
  );
  if let Some(note) = &d.note {
    c.put(
      x,
      inner.y,
      &format!(" · {}", clean(note)),
      time_x.saturating_sub(x + 1),
      c.dim(),
    );
  }

  for (i, line) in wrap(&clean_lines(&d.task), inner.width as usize, max_lines)
    .iter()
    .enumerate()
  {
    c.put(inner.x, inner.y + 1 + i as u16, line, inner.width, c.text());
  }

  let facts_y = inner.bottom().saturating_sub(2);
  let half = inner.width / 2;
  let fact = |c: &mut Canvas<'_>, x: u16, y: u16, label: &str, value: &str, room: u16| {
    let used = c.put(x, y, label, room, c.dim());
    c.put(
      x + used + 1,
      y,
      value,
      room.saturating_sub(used + 1),
      c.text(),
    );
  };
  let pid = d.pid.map_or("none".to_string(), |p| p.to_string());
  let claims = if d.claims.is_empty() {
    "none".to_string()
  } else {
    d.claims.join(", ")
  };
  fact(c, inner.x, facts_y, "started", &d.started_clock, half - 1);
  fact(c, inner.x + half, facts_y, "pid", &pid, inner.width - half);
  fact(c, inner.x, facts_y + 1, "cwd", &d.cwd, half - 1);
  fact(
    c,
    inner.x + half,
    facts_y + 1,
    "claims",
    &claims,
    inner.width - half,
  );
}

/// Keeps a task's line breaks but drops control characters.
fn clean_lines(text: &str) -> String {
  text.lines().map(clean).collect::<Vec<_>>().join("\n")
}

fn telemetry(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  let inner = c.panel(area, "Telemetry");
  let Some(d) = &view.detail else {
    return;
  };
  // C10: a terminal has one font size, so the large numbers are bold and
  // bright, on a row of their own.
  let column = 22;
  c.put(inner.x, inner.y, "last output", column, c.dim());
  if d.alive {
    c.put(
      inner.x,
      inner.y + 1,
      &format!("{} ago", clock_span(d.last_output_secs)),
      column,
      c.bright(),
    );
    if d.state == State::Quiet {
      c.put(
        inner.x,
        inner.y + 2,
        "◌ screen is not changing",
        column + 6,
        c.dim(),
      );
    }
  } else {
    c.put(inner.x, inner.y + 1, "ended", column, c.bright());
  }
  if let Some(waiting) = d.waiting_secs {
    let x = inner.x + column;
    let warn = Style::new().fg(theme.warn);
    c.put(x, inner.y, "waiting on you", column, c.dim());
    c.put(
      x,
      inner.y + 1,
      &clock_span(waiting),
      column,
      warn.add_modifier(Modifier::BOLD),
    );
    c.put(x, inner.y + 2, "▲ needs an answer", column, warn);
  }
  // TODO(v2): token accounting would add a number to the line that M5 draws here.
  if inner.width >= column * 2 + 30 {
    c.put_right(
      inner.right(),
      inner.y,
      "output rate, cpu and memory",
      c.dim(),
    );
    c.put_right(inner.right(), inner.y + 1, "arrive in phase 3", c.dim());
  }
}

fn last_output(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  let inner = c.panel(area, "Last output");
  let Some(d) = &view.detail else {
    return;
  };
  let used = d
    .screen
    .iter()
    .rposition(|(line, _)| !line.trim().is_empty())
    .map_or(0, |i| i + 1);
  if used == 0 {
    c.put(
      inner.x,
      inner.y,
      "Nothing on its screen yet.",
      inner.width,
      c.dim(),
    );
    return;
  }
  let first = used.saturating_sub(inner.height as usize);
  for (i, (line, waiting)) in d.screen[first..used].iter().enumerate() {
    let style = if *waiting && d.state == State::NeedsInput {
      Style::new().fg(theme.warn)
    } else {
      c.text()
    };
    // Cut without an ellipsis: this is a window onto a wider screen.
    let y = inner.y + i as u16;
    if y < inner.bottom() {
      c.buf
        .set_stringn(inner.x, y, clean(line), inner.width as usize, style);
    }
  }
}

fn status_line(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  let x = area.x + 1;
  match view.shim_up_secs {
    Some(secs) => {
      let mut used = c.put(x, area.y, "●", 1, Style::new().fg(theme.good)) + 1;
      used += c.put(
        x + used,
        area.y,
        &format!("mcp shim up {}", rough_span(secs)),
        40,
        c.text(),
      );
      used += c.put(x + used, area.y, " · stdio · tools ", 20, c.dim());
      c.put(
        x + used,
        area.y,
        "spawn_agent list_agents get_result",
        40,
        c.text(),
      );
    }
    None => {
      let used = c.put(x, area.y, "○", 1, c.dim()) + 1;
      c.put(
        x + used,
        area.y,
        &format!("no mcp shim seen yet · socket {}", view.socket),
        area.width - 30,
        c.dim(),
      );
    }
  }
  let calls = match view.shim_calls {
    1 => "1 call".to_string(),
    n => format!("{n} calls"),
  };
  c.put_right(area.right() - 1, area.y, &calls, c.dim());
}

fn key_hints(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  c.fill(area, theme.bar);
  let x = area.x + 1;
  if view.closing {
    c.put(
      x,
      area.y,
      "Closing agents. Press q again to stop them at once.",
      area.width - 2,
      Style::new().fg(theme.warn),
    );
    return;
  }
  if let Some(notice) = &view.notice {
    c.put(
      x,
      area.y,
      &clean(notice),
      area.width - 2,
      Style::new().fg(theme.warn),
    );
    return;
  }
  let hints = [
    ("↑↓", "select"),
    ("enter", "attach"),
    ("1-9", "attach"),
    ("t", "telemetry"),
    ("n", "new"),
    ("x", "close"),
    ("d", "dismiss"),
    ("f", "findings"),
    ("q", "quit"),
  ];
  // A narrow pane gets smaller gaps, so that quit stays on the line.
  let gap = if area.width >= 110 { 3 } else { 2 };
  let mut at = x;
  for (key, label) in hints {
    if at + (width(key) + width(label)) as u16 + 2 > area.right() {
      break;
    }
    at += c.put(
      at,
      area.y,
      key,
      8,
      Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
    ) + 1;
    at += c.put(at, area.y, label, 16, c.text()) + gap;
  }
}

/// The size of the text area of the findings overlay for a pane size.
pub fn pager_text_size(cols: u16, rows: u16) -> (usize, usize) {
  let area = pager_area(Rect::new(0, 0, cols, rows));
  (
    area.width.saturating_sub(4) as usize,
    area.height.saturating_sub(4) as usize,
  )
}

fn pager_area(area: Rect) -> Rect {
  let width = area.width.saturating_sub(8).min(110);
  let height = area.height.saturating_sub(4);
  Rect::new(
    area.x + (area.width - width) / 2,
    area.y + (area.height - height) / 2,
    width,
    height,
  )
}

/// The lines the findings overlay shows for a file's text.
pub fn pager_lines(text: &str, width: usize) -> Vec<String> {
  let mut lines = Vec::new();
  for line in text.lines() {
    let wrapped = wrap(&clean(line), width, usize::MAX);
    if wrapped.is_empty() {
      lines.push(String::new());
    }
    lines.extend(wrapped);
  }
  lines
}

fn draw_modal(c: &mut Canvas<'_>, modal: &Modal, area: Rect) {
  let theme = c.theme;
  let centred = |width: u16, height: u16| {
    let width = width.min(area.width - 4);
    let height = height.min(area.height - 2);
    Rect::new(
      area.x + (area.width - width) / 2,
      area.y + (area.height - height) / 2,
      width,
      height,
    )
  };
  match modal {
    Modal::Confirm { title, lines } => {
      let wide = lines
        .iter()
        .map(|l| width(l))
        .max()
        .unwrap_or(0)
        .max(width(title) + 2) as u16;
      let rect = centred(wide + 6, lines.len() as u16 + 4);
      c.fill(rect, theme.bar);
      let inner = c.panel(rect, title);
      for (i, line) in lines.iter().enumerate() {
        c.put(inner.x, inner.y + 1 + i as u16, line, inner.width, c.text());
      }
    }
    Modal::Input { title, text, hint } => {
      let rect = centred(90, 6);
      c.fill(rect, theme.bar);
      let inner = c.panel(rect, title);
      // Show the end of a long line, where the typing happens.
      let room = inner.width.saturating_sub(3) as usize;
      let mut shown: String = text.clone();
      while width(&shown) > room {
        shown.remove(0);
      }
      c.put(inner.x, inner.y + 1, "> ", 2, Style::new().fg(theme.accent));
      let used = c.put(
        inner.x + 2,
        inner.y + 1,
        &shown,
        inner.width - 2,
        c.bright(),
      );
      c.put(
        inner.x + 2 + used,
        inner.y + 1,
        "▏",
        1,
        Style::new().fg(theme.accent),
      );
      c.put(inner.x, inner.y + 3, hint, inner.width, c.dim());
    }
    Modal::Pager {
      title,
      lines,
      offset,
    } => {
      let rect = pager_area(area);
      c.fill(rect, theme.bar);
      let inner = c.panel(rect, title);
      let rows = inner.height.saturating_sub(2) as usize;
      for (i, line) in lines.iter().skip(*offset).take(rows).enumerate() {
        let style = if line.starts_with('#') {
          Style::new().fg(theme.title).add_modifier(Modifier::BOLD)
        } else {
          c.text()
        };
        c.put(inner.x, inner.y + i as u16, line, inner.width, style);
      }
      let end = (*offset + rows).min(lines.len());
      let place = format!(
        "lines {}-{end} of {}   ↑↓ scroll   esc close",
        (*offset + 1).min(end),
        lines.len()
      );
      c.put(inner.x, inner.bottom() - 1, &place, inner.width, c.dim());
    }
  }
}
