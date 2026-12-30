//! The dashboard (spec section 13.1): drawn from plain data, so the same
//! code paints the real screen and the snapshots in the tests.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Modifier, Style};

use crate::manager::findings::Item;
use crate::manager::status::State;
use crate::manager::telemetry::{Stats, TEN_MINUTES, columns};
use crate::manager::usage::Spent;
use crate::paths::clock_span;
use crate::tui::canvas::Canvas;
use crate::tui::text::{acus, bytes, clean, count, percent, rough_span, short_count, width, wrap};
use crate::tui::theme::Theme;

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
  /// Output rate, CPU and memory.
  pub stats: Stats,
  /// Lines per minute in each ten seconds of the last ten minutes, oldest first.
  pub rate: Vec<f64>,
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
  /// What the agents used today and this month. None when token counts are off.
  pub spent: Option<Spent>,
}

/// Paints the whole dashboard into the buffer.
pub fn render(view: &View, theme: &Theme, buf: &mut Buffer) {
  let area = *buf.area();
  let mut c = Canvas { buf, theme };
  if c.too_small() {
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
  let telemetry_height = 6;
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

  let states: Vec<State> = view.rows.iter().map(|r| r.state).collect();
  c.state_counts(&states, area.x, area.right() - 1, area.y);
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
    // A done agent is still open at its prompt. One that has left says so.
    let word = match row.state {
      State::Closed => "closed",
      state => state.word(),
    };
    let state_x = c.put_right(inner.right(), y, &format!("{word}  {time:>7}"), state_style);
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
  let inner = c.panel(area, "Telemetry");
  // With token counts on, the box is about what the agents used. Without
  // them it shows what kevin can see by itself: how much the agent prints.
  match &view.detail {
    Some(d) if d.stats.usage_on => used(c, view, Some(d), inner),
    Some(d) => output_rate(c, d, inner),
    // The totals are worth showing with no agent in the list too.
    None if view.spent.is_some() => used(c, view, None, inner),
    None => {}
  }
}

/// CPU and memory for the last line: the current value of a running agent,
/// the peak of one that has ended.
fn process_numbers(d: &Detail) -> (String, String) {
  let cpu = match (d.alive, d.stats.cpu) {
    (true, Some(cpu)) => percent(cpu),
    (false, _) if d.stats.samples > 0 => format!("peak {}", percent(d.stats.cpu_peak)),
    _ => "–".to_string(),
  };
  let mem = match (d.alive, d.stats.rss) {
    (true, Some(rss)) => bytes(rss),
    (false, _) if d.stats.samples > 0 => format!("peak {}", bytes(d.stats.rss_peak)),
    _ => "–".to_string(),
  };
  (cpu, mem)
}

/// The last line of the Telemetry box: plain numbers, and the hint for the
/// full view when there is room for it.
///
/// `spare` are the items that go before the hint does, the first one
/// first. `needed` go only when the line is too narrow even without the hint.
fn thin_line(
  c: &mut Canvas<'_>,
  inner: Rect,
  mut items: Vec<(&str, String)>,
  spare: &[&str],
  needed: &[&str],
) {
  let y = inner.y + 3;
  let room = inner.width as usize;
  let width_of = |items: &[(&str, String)]| -> usize {
    let texts = items
      .iter()
      .map(|(label, value)| width(label) + 1 + width(value));
    texts.sum::<usize>() + 3 * items.len().saturating_sub(1)
  };
  // The hint is also in the key hints below.
  let hint = "full telemetry";
  let hint_room = 4 + width(hint) + 2;
  for label in spare {
    if width_of(&items) + hint_room <= room {
      break;
    }
    items.retain(|(name, _)| name != label);
  }
  let with_hint = width_of(&items) + hint_room <= room;
  if !with_hint {
    for label in needed {
      if width_of(&items) <= room {
        break;
      }
      items.retain(|(name, _)| name != label);
    }
  }
  let limit = if with_hint {
    inner.right() - (width(hint) as u16 + 4)
  } else {
    inner.right()
  };
  let mut at = inner.x;
  for (i, (label, value)) in items.iter().enumerate() {
    if i > 0 {
      at += c.put(at, y, " · ", limit.saturating_sub(at), c.dim());
    }
    at += c.put(at, y, label, limit.saturating_sub(at), c.dim()) + 1;
    at += c.put(at, y, value, limit.saturating_sub(at), c.text());
  }
  if with_hint {
    let right = c.put_right(inner.right(), y, hint, c.text());
    c.put_right(right.saturating_sub(1), y, "t", c.key());
  }
}

/// One column of the Telemetry box: a label, a large number, and a line
/// under it.
struct Group {
  label: &'static str,
  value: String,
  value_style: Style,
  /// What can stand under the number, the longest text first.
  under: Vec<String>,
  under_style: Style,
}

impl Group {
  fn under_at(&self, choice: usize) -> &str {
    self.under.get(choice).map_or("", String::as_str)
  }

  fn width_with(&self, choice: usize) -> usize {
    width(self.label)
      .max(width(&self.value))
      .max(width(self.under_at(choice)))
  }

  /// The choice that takes the least room.
  fn shortest(&self) -> usize {
    self.under.len().saturating_sub(1)
  }
}

/// A cost and the tokens it was for: "1.82 ACUs" and "for 2.4M tokens".
/// Without a cost figure the tokens are the number.
fn cost(acu: Option<f64>, tokens: u64) -> (String, String) {
  match acu {
    Some(acu) => (
      format!("{} ACUs", acus(acu)),
      format!("for {} tokens", short_count(tokens)),
    ),
    None => (format!("{} tokens", short_count(tokens)), String::new()),
  }
}

/// The groups about the selected agent: when it last printed, how long it
/// has waited, and what it used.
fn agent_groups(c: &Canvas<'_>, d: &Detail) -> Vec<Group> {
  let warn = Style::new().fg(c.theme.warn);
  let mut groups = Vec::new();
  let (value, under) = match (d.alive, d.state) {
    (false, _) => ("ended".to_string(), Vec::new()),
    (true, State::Quiet) => (
      format!("{} ago", clock_span(d.last_output_secs)),
      vec![
        "◌ screen is not changing".to_string(),
        "◌ no change".to_string(),
      ],
    ),
    (true, _) => (
      format!("{} ago", clock_span(d.last_output_secs)),
      Vec::new(),
    ),
  };
  groups.push(Group {
    label: "last output",
    value,
    value_style: c.bright(),
    under,
    under_style: c.dim(),
  });
  if let Some(waiting) = d.waiting_secs {
    groups.push(Group {
      label: "waiting on you",
      value: clock_span(waiting),
      value_style: warn.add_modifier(Modifier::BOLD),
      under: vec!["▲ needs an answer".to_string()],
      under_style: warn,
    });
  }
  groups.push(match &d.stats.usage {
    Some(usage) => {
      let (value, tokens) = cost(usage.acus, usage.tokens());
      let cached = usage.cached_percent().map(|p| format!("{p}% cached"));
      let under = match (tokens.is_empty(), cached) {
        (false, Some(cached)) => vec![format!("{tokens} · {cached}"), tokens],
        (false, None) => vec![tokens],
        (true, Some(cached)) => vec![cached],
        (true, None) => Vec::new(),
      };
      Group {
        label: "this agent",
        value,
        value_style: c.bright(),
        under,
        under_style: c.text(),
      }
    }
    // The agent CLI writes its file when a turn is over.
    None => Group {
      label: "this agent",
      value: "not available yet".to_string(),
      value_style: c.text(),
      under: vec!["after its first turn".to_string()],
      under_style: c.dim(),
    },
  });
  groups
}

/// The Telemetry box with token counts on: what the selected agent used,
/// and what all agents used today and this month.
fn used(c: &mut Canvas<'_>, view: &View, d: Option<&Detail>, inner: Rect) {
  let mut groups = d.map_or(Vec::new(), |d| agent_groups(c, d));
  // The agent's own figures are the last of its groups.
  let agent_at = groups.len().saturating_sub(1);
  let today_at = groups.len();
  let mut today = None;
  if let Some(spent) = &view.spent {
    for (label, sum) in [
      ("all agents today", spent.today),
      ("this month", spent.month),
    ] {
      let agents = match sum.agents {
        1 => "1 agent".to_string(),
        n => format!("{n} agents"),
      };
      let (value, tokens) = match sum.agents {
        0 => ("–".to_string(), String::new()),
        _ => cost(sum.acus, sum.tokens),
      };
      let under = match tokens.is_empty() {
        false => vec![format!("{tokens} · {agents}"), tokens, agents],
        true => vec![agents],
      };
      if today.is_none() && sum.agents > 0 {
        today = Some(value.clone());
      }
      groups.push(Group {
        label,
        value,
        value_style: c.bright(),
        under,
        under_style: c.text(),
      });
    }
  }

  // As many groups as fit with their shortest lines, from the left.
  const GAP: usize = 3;
  let room = inner.width as usize;
  let mut shown = 0;
  let mut taken = 0;
  for group in &groups {
    let more = group.width_with(group.shortest()) + if shown > 0 { GAP } else { 0 };
    if taken + more > room {
      break;
    }
    taken += more;
    shown += 1;
  }
  // Then the lines under the numbers grow, one step for every group in
  // turn, for as long as there is room.
  let mut choices: Vec<usize> = groups.iter().map(Group::shortest).collect();
  let mut grew = true;
  while grew {
    grew = false;
    for (group, choice) in groups.iter().zip(&mut choices).take(shown) {
      if *choice == 0 {
        continue;
      }
      let grown = taken - group.width_with(*choice) + group.width_with(*choice - 1);
      if grown <= room {
        taken = grown;
        *choice -= 1;
        grew = true;
      }
    }
  }
  // Room left over widens the gaps, up to twice.
  let gaps = shown.saturating_sub(1).max(1);
  let gap = (GAP + (room - taken) / gaps).min(GAP * 2);
  let mut x = inner.x;
  for (group, choice) in groups.iter().zip(&choices).take(shown) {
    let width = group.width_with(*choice) as u16;
    c.put(x, inner.y, group.label, width, c.dim());
    c.put(x, inner.y + 1, &group.value, width, group.value_style);
    c.put(
      x,
      inner.y + 2,
      group.under_at(*choice),
      width,
      group.under_style,
    );
    x += width + gap as u16;
  }

  // What had no room above is on the last line, as plain numbers.
  let Some(d) = d else {
    return;
  };
  let usage = d.stats.usage.as_ref();
  let (cpu, mem) = process_numbers(d);
  let rate = d.stats.rate_now.round() as u64;
  let mut items = Vec::new();
  if shown <= agent_at
    && let Some(usage) = usage
  {
    items.push(("agent", cost(usage.acus, usage.tokens()).0));
  }
  if shown <= today_at
    && let Some(today) = today
  {
    items.push(("today", today));
  }
  items.push(("cpu", cpu));
  items.push(("mem", mem));
  items.push(("output", format!("{rate} lines/min")));
  if let Some(model) = usage.and_then(|u| u.model.as_deref()) {
    items.push(("model", clean(model)));
  }
  if let Some(effort) = usage.and_then(|u| u.effort.as_deref()) {
    items.push(("effort", clean(effort)));
  }
  if let Some(usage) = usage {
    items.push(("model calls", count(usage.model_calls)));
  }
  thin_line(
    c,
    inner,
    items,
    &["model calls", "effort", "output"],
    &["cpu", "mem", "model"],
  );
}

/// The Telemetry box without token counts: how much the agent prints.
fn output_rate(c: &mut Canvas<'_>, d: &Detail, inner: Rect) {
  let theme = c.theme;
  // C10: a terminal has one font size, so the large numbers are bold and
  // bright, on a row of their own.
  let column: u16 = if inner.width >= 80 { 22 } else { 18 };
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
        column * 2 - 1,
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
    c.put(x, inner.y + 2, "▲ needs an answer", column - 1, warn);
  }

  // The output rate of the last ten minutes, as bars over two rows.
  let x = inner.x + column * 2;
  let room = inner.right().saturating_sub(x);
  if room >= 10 {
    // The numbers carry their unit. With less room the label shrinks
    // first, then the numbers.
    let now = d.stats.rate_now.round() as u64;
    let peak = d.stats.rate_peak.round() as u64;
    let full = format!("{now} lines/min now · peak {peak}");
    let current = format!("{now} lines/min now");
    let short = format!("{now} lines/min");
    let choices = [
      ("output rate, last 10 min", &full),
      ("output rate", &full),
      ("output", &full),
      ("output rate", &current),
      ("output", &current),
      ("output", &short),
      ("", &short),
    ];
    let fits = |label: &str, numbers: &str| {
      let gap = if label.is_empty() { 0 } else { 2 };
      width(label) + gap + width(numbers) <= room as usize
    };
    match choices.iter().find(|(label, numbers)| fits(label, numbers)) {
      Some((label, numbers)) => {
        c.put(x, inner.y, label, room, c.dim());
        c.put_right(inner.right(), inner.y, numbers, c.dim());
      }
      None => {
        c.put(x, inner.y, "lines/min", room, c.dim());
      }
    }
    // The whole width is the ten minutes. With less room than sixty
    // columns, a column covers more than one ten-second bucket.
    let bars = columns(&d.rate, TEN_MINUTES, room as usize);
    let top = bars.iter().copied().fold(1.0, f64::max);
    c.bars(Rect::new(x, inner.y + 1, room, 2), &bars, top, theme.title);
  }

  let (cpu, mem) = process_numbers(d);
  let items = vec![
    ("cpu", cpu),
    ("mem", mem),
    ("tokens", "not set up".to_string()),
  ];
  thin_line(c, inner, items, &[], &["cpu", "mem"]);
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
  // An agent that waits gets a hint on the box's last row: the answer is
  // one key away.
  let asking = d.state == State::NeedsInput && inner.height >= 4;
  let rows = if asking {
    inner.height - 2
  } else {
    inner.height
  };
  if asking {
    let y = inner.bottom() - 1;
    let used = c.put(inner.x, y, "enter", 5, c.key()) + 1;
    c.put(
      inner.x + used,
      y,
      "attach and answer",
      inner.width - used,
      c.text(),
    );
  }
  let first = used.saturating_sub(rows as usize);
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
