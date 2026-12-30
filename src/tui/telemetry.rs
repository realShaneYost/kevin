//! The telemetry view (spec section 13.3): a table with one row per agent,
//! and larger charts for the highlighted one. Drawn from plain data, like
//! the dashboard.
//!
//! The figures come from this machine's process table and from the export
//! files the agent CLI writes. They are only drawn. Nothing is stored or sent.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};

use crate::manager::sampler::Machine;
use crate::manager::status::State;
use crate::manager::telemetry::{Series, Stats, TEN_MINUTES, Window, columns};
use crate::paths::clock_span;
use crate::tui::canvas::Canvas;
use crate::tui::text::{acus, bytes, clean, count, percent, rough_span, short_count, width};
use crate::tui::theme::Theme;

/// The order of the table's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
  /// Agents that wait on the user first.
  #[default]
  Waiting,
  State,
  Name,
  Cpu,
}

impl Sort {
  pub fn next(self) -> Sort {
    match self {
      Sort::Waiting => Sort::State,
      Sort::State => Sort::Name,
      Sort::Name => Sort::Cpu,
      Sort::Cpu => Sort::Waiting,
    }
  }

  fn label(self) -> &'static str {
    match self {
      Sort::Waiting => "sorted by who is waiting on you",
      Sort::State => "sorted by state",
      Sort::Name => "sorted by name",
      Sort::Cpu => "sorted by cpu",
    }
  }
}

/// One row of the table.
#[derive(Debug, Clone)]
pub struct TableRow {
  pub name: String,
  pub state: State,
  pub alive: bool,
  /// When the agent ended, as `HH:MM`.
  pub ended_clock: Option<String>,
  pub last_output_secs: u64,
  pub waiting_secs: Option<u64>,
  /// The name of the agent's findings file.
  pub findings_file: String,
  pub stats: Stats,
  /// The last ten minutes.
  pub series: Series,
}

/// The highlighted agent, for the charts and the row of facts.
#[derive(Debug, Clone)]
pub struct Detail {
  pub name: String,
  pub alive: bool,
  pub window: Window,
  /// The values of the window.
  pub series: Series,
  /// How many values the window holds when it is full. An agent younger
  /// than the window has fewer, and its charts start part of the way in.
  pub slots: usize,
  /// The clock times at the left and the right edge of the charts.
  pub from_clock: String,
  pub to_clock: String,
  pub stats: Stats,
  pub running_secs: u64,
  pub last_output_secs: u64,
  pub waiting_secs: Option<u64>,
  pub pid: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct View {
  pub rows: Vec<TableRow>,
  pub selected: Option<usize>,
  pub sort: Sort,
  pub detail: Option<Detail>,
  pub machine: Option<Machine>,
  /// Processes of all running agents together.
  pub agent_processes: u32,
  pub shim_up_secs: Option<u64>,
  pub shim_calls: u64,
  pub notice: Option<String>,
}

const NONE: &str = "–";

/// Paints the whole view into the buffer.
pub fn render(view: &View, theme: &Theme, buf: &mut Buffer) {
  let area = *buf.area();
  let mut c = Canvas { buf, theme };
  if c.too_small() {
    return;
  }
  top_bar(&mut c, view, Rect::new(area.x, area.y, area.width, 1));

  // The table takes what its rows need, up to under half of the pane.
  let main = Rect::new(area.x, area.y + 1, area.width, area.height - 3);
  let wanted = view.rows.len() as u16 + 3;
  let table_height = wanted.clamp(5, (main.height * 45 / 100).max(5));
  table(
    &mut c,
    view,
    Rect::new(main.x, main.y, main.width, table_height),
  );
  detail(
    &mut c,
    view,
    Rect::new(
      main.x,
      main.y + table_height,
      main.width,
      main.height - table_height,
    ),
  );

  machine_line(
    &mut c,
    view,
    Rect::new(area.x, area.bottom() - 2, area.width, 1),
  );
  key_hints(
    &mut c,
    view,
    Rect::new(area.x, area.bottom() - 1, area.width, 1),
  );
}

fn top_bar(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  c.fill(area, theme.bar);
  let y = area.y;
  let mut at = area.x + 1;
  at += c.put(at, y, "esc", 3, c.key()) + 1;
  at += c.put(at, y, "dashboard", 9, c.text()) + 2;
  at += c.put(at, y, "│", 1, Style::new().fg(theme.border)) + 2;
  at += c.put(
    at,
    y,
    "telemetry",
    9,
    Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
  ) + 2;
  // How the table is ordered comes first. The counts follow when they fit.
  at += c.put(at, y, view.sort.label(), 40, c.dim()) + 3;
  let states: Vec<State> = view.rows.iter().map(|r| r.state).collect();
  c.state_counts(&states, at, area.right() - 1, y);
}

/// Where the table's columns start, and how wide they are.
struct Columns {
  name: (u16, u16),
  state: (u16, u16),
  last: (u16, u16),
  waiting: (u16, u16),
  rate: (u16, u16),
  cpu: (u16, u16),
  mem: (u16, u16),
  /// Dropped in a narrow pane.
  tokens: Option<(u16, u16)>,
}

impl Columns {
  fn new(inner: Rect) -> Columns {
    let wide = inner.width >= 120;
    let gap = if wide { 3 } else { 2 };
    let name_width = if wide { 22 } else { 16 };
    let tokens_width = if wide { 8 } else { 0 };
    let fixed = 2 + name_width + 14 + 12 + 9 + tokens_width;
    let rest = inner.width.saturating_sub(fixed + 2 * gap);
    // The three columns with graphs share what is left.
    let rate_width = rest * 40 / 100;
    let cpu_width = rest * 28 / 100;
    let mem_width = rest - rate_width - cpu_width;
    let mut x = inner.x + 2;
    let mut take = |width: u16, gap: u16| {
      let column = (x, width);
      x += width + gap;
      column
    };
    Columns {
      name: take(name_width, 0),
      state: take(14, 0),
      last: take(12, 0),
      waiting: take(9, 0),
      rate: take(rate_width, gap),
      cpu: take(cpu_width, gap),
      mem: take(mem_width, 0),
      tokens: wide.then(|| take(tokens_width, 0)),
    }
  }
}

/// The scale of a CPU graph: one whole core, or more when the agent used more.
fn cpu_top(values: &[f64]) -> f64 {
  values.iter().copied().fold(100.0, f64::max)
}

fn highest(values: &[f64]) -> f64 {
  values.iter().copied().fold(0.0, f64::max)
}

fn table(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  let inner = c.panel(area, &format!("All agents ({})", view.rows.len()));
  if inner.height == 0 {
    return;
  }
  let col = Columns::new(inner);
  let y = inner.y;
  for (column, label) in [
    (col.name, "agent"),
    (col.state, "state"),
    (col.last, "last output"),
    (col.waiting, "waiting"),
    (
      col.rate,
      if col.rate.1 >= 17 {
        "output, lines/min"
      } else {
        "lines/min"
      },
    ),
    (col.cpu, "cpu"),
    (col.mem, "mem"),
  ] {
    c.put(column.0, y, label, column.1, c.dim());
  }
  if let Some((x, width)) = col.tokens {
    c.put_right(x + width, y, "tokens", c.dim());
  }
  if view.rows.is_empty() {
    c.put(inner.x, y + 1, "No agents yet.", inner.width, c.dim());
    return;
  }

  // Only the table scrolls, and only to keep the selected row in sight.
  let visible = (inner.height - 1) as usize;
  let selected = view.selected.unwrap_or(0);
  let first = selected
    .saturating_sub(visible.saturating_sub(1))
    .min(view.rows.len().saturating_sub(visible));
  for (i, row) in view.rows.iter().enumerate().skip(first).take(visible) {
    let y = inner.y + 1 + (i - first) as u16;
    let is_selected = view.selected == Some(i);
    let bg = if is_selected {
      c.fill(
        Rect::new(inner.x - 1, y, inner.width + 2, 1),
        theme.selected,
      );
      theme.selected
    } else {
      theme.bg
    };
    let state_colour = Style::new().fg(theme.state(row.state)).bg(bg);
    let text = c.text().bg(bg);
    let dim = c.dim().bg(bg);
    c.put(inner.x, y, row.state.glyph(), 1, state_colour);
    let name = if is_selected { c.bright().bg(bg) } else { text };
    c.put(col.name.0, y, &row.name, col.name.1 - 1, name);

    let state = match (&row.ended_clock, row.alive) {
      (Some(clock), false) => format!("{} {clock}", row.state.word()),
      _ => row.state.word().to_string(),
    };
    c.put(col.state.0, y, &state, col.state.1 - 1, state_colour);

    if !row.alive {
      // A finished agent: where its findings are, and how large it got.
      c.put(col.last.0, y, NONE, 1, dim);
      c.put(col.waiting.0, y, NONE, 1, dim);
      c.put(
        col.rate.0,
        y,
        &row.findings_file,
        col.rate.1,
        Style::new().fg(theme.good).bg(bg),
      );
      c.put(col.cpu.0, y, NONE, 1, dim);
      let peak = if row.stats.samples > 0 {
        format!("peak {}", bytes(row.stats.rss_peak))
      } else {
        NONE.to_string()
      };
      c.put(col.mem.0, y, &peak, col.mem.1, dim);
    } else {
      let last = format!("{} ago", clock_span(row.last_output_secs));
      c.put(col.last.0, y, &last, col.last.1 - 1, text);
      match row.waiting_secs {
        Some(secs) => {
          let warn = Style::new()
            .fg(theme.warn)
            .bg(bg)
            .add_modifier(Modifier::BOLD);
          c.put(col.waiting.0, y, &clock_span(secs), col.waiting.1 - 1, warn);
        }
        None => {
          c.put(col.waiting.0, y, NONE, 1, dim);
        }
      }
      graph(
        c,
        col.rate,
        y,
        &row.series.rate,
        highest(&row.series.rate).max(1.0),
        theme.title,
        None,
      );
      let cpu = row.stats.cpu.map(percent);
      graph(
        c,
        col.cpu,
        y,
        &row.series.cpu,
        cpu_top(&row.series.cpu),
        theme.accent,
        Some((cpu.as_deref().unwrap_or(NONE), 5, text)),
      );
      let mem = row.stats.rss.map(bytes);
      graph(
        c,
        col.mem,
        y,
        &row.series.rss,
        highest(&row.series.rss).max(1.0),
        theme.good,
        Some((mem.as_deref().unwrap_or(NONE), 7, text)),
      );
    }
    if let Some((x, width)) = col.tokens {
      let tokens = row.stats.tokens.map_or(NONE.to_string(), short_count);
      c.put_right(x + width, y, &tokens, dim);
    }
  }
}

/// A one-row graph in a table column, with a number after it when given.
fn graph(
  c: &mut Canvas<'_>,
  column: (u16, u16),
  y: u16,
  values: &[f64],
  top: f64,
  color: Color,
  number: Option<(&str, u16, Style)>,
) {
  let (x, total) = column;
  let number_width = number.map_or(0, |(_, width, _)| width + 1);
  let room = total.saturating_sub(number_width);
  // In a narrow column the number matters more than the graph.
  if room >= 4 {
    let fitted = columns(values, TEN_MINUTES, room as usize);
    c.bars(Rect::new(x, y, room, 1), &fitted, top, color);
  }
  if let Some((text, _, style)) = number {
    let at = if room >= 4 { x + room + 1 } else { x };
    c.put(at, y, text, total.saturating_sub(at - x), style);
  }
}

fn window_label(d: &Detail) -> String {
  match d.window {
    Window::TenMinutes => format!("{}, last 10 min", d.name),
    Window::Hour => format!("{}, last hour", d.name),
    Window::SinceStart => format!("{}, since start ({})", d.name, clock_span(d.running_secs)),
  }
}

fn detail(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  let Some(d) = &view.detail else {
    let inner = c.panel(area, "No agent selected");
    c.put(
      inner.x,
      inner.y,
      "Charts appear here once an agent is running.",
      inner.width,
      c.dim(),
    );
    return;
  };
  let inner = c.panel(area, &window_label(d));
  if inner.height < 2 {
    return;
  }

  // The row of plain facts sits at the bottom of the box.
  let facts_y = inner.bottom() - 2;
  let waiting = d.waiting_secs.map(clock_span);
  let usage = d.stats.usage.as_ref();
  let mut facts: Vec<(&str, String, Style)> = vec![
    (
      "last output",
      if d.alive {
        format!("{} ago", clock_span(d.last_output_secs))
      } else {
        "ended".to_string()
      },
      c.text(),
    ),
    (
      "waiting on you",
      waiting.unwrap_or(NONE.to_string()),
      if d.waiting_secs.is_some() {
        Style::new().fg(theme.warn).add_modifier(Modifier::BOLD)
      } else {
        c.text()
      },
    ),
    ("uptime", clock_span(d.running_secs), c.text()),
    ("child processes", d.stats.children.to_string(), c.text()),
    (
      "output total",
      format!("{} lines", count(d.stats.lines_total)),
      c.text(),
    ),
    (
      "pid",
      d.pid.map_or(NONE.to_string(), |pid| pid.to_string()),
      c.text(),
    ),
  ];
  if let Some(usage) = usage {
    // A narrow pane has no tokens chart, so the count goes here.
    if inner.width < 120 {
      let tokens = format!(
        "{} / {}",
        short_count(usage.prompt_tokens),
        short_count(usage.completion_tokens)
      );
      facts.push(("tokens in/out", tokens, c.text()));
    }
    if let Some(cost) = usage.acus {
      facts.push(("acus", acus(cost), c.text()));
    }
    if let Some(model) = &usage.model {
      facts.push(("model", clean(model), c.text()));
    }
    if let Some(effort) = &usage.effort {
      facts.push(("effort", clean(effort), c.text()));
    }
    facts.push(("model calls", count(usage.model_calls), c.text()));
    // What the agent used matters more than its process. Those facts go
    // first when the row is too narrow for all of them.
    let make_room = [
      "pid",
      "child processes",
      "output total",
      "model calls",
      "effort",
    ];
    for label in make_room {
      if inner.width / facts.len() as u16 >= 16 {
        break;
      }
      facts.retain(|(name, _, _)| *name != label);
    }
  }
  let each = inner.width / facts.len() as u16;
  for (i, (label, value, style)) in facts.iter().enumerate() {
    let x = inner.x + i as u16 * each;
    c.put(x, facts_y, label, each - 1, c.dim());
    c.put(x, facts_y + 1, value, each - 1, *style);
  }

  // The charts: a label row, the bars, the time axis, and a summary row.
  // Capped in height, so a tall pane does not get towers.
  let above_facts = inner.height.saturating_sub(3);
  if above_facts < 5 {
    return;
  }
  let chart_height = (above_facts - 3).min((inner.height / 2).max(12));
  let charts = if inner.width >= 120 { 4 } else { 3 };
  let gap = 3;
  let chart_width = (inner.width - gap * (charts - 1)) / charts;
  let rate = &d.series.rate;
  let mean = |values: &[f64]| {
    if values.is_empty() {
      0.0
    } else {
      values.iter().sum::<f64>() / values.len() as f64
    }
  };
  let sampled = d.stats.samples > 0;
  // Without figures the tokens chart stays empty, floor and all.
  let token_values: &[f64] = if usage.is_some() {
    &d.series.tokens
  } else {
    &[]
  };

  for index in 0..charts {
    let x = inner.x + index * (chart_width + gap);
    let plot = Rect::new(x, inner.y + 1, chart_width, chart_height);
    let axis_y = plot.bottom();
    let (label, now, summary, values, top, colour): (&str, String, String, &[f64], f64, Color) =
      match index {
        0 => (
          "output, lines/min",
          format!("{}", d.stats.rate_now.round() as u64),
          format!(
            "peak {} · avg {} lines/min",
            highest(rate).round() as u64,
            mean(rate).round() as u64
          ),
          rate,
          highest(rate).max(1.0),
          theme.title,
        ),
        1 => (
          "cpu, with child processes",
          d.stats.cpu.map_or(NONE.to_string(), percent),
          if sampled {
            format!(
              "peak {} · avg {}",
              percent(highest(&d.series.cpu) as f32),
              percent(mean(&d.series.cpu) as f32)
            )
          } else {
            "no samples yet".to_string()
          },
          &d.series.cpu,
          cpu_top(&d.series.cpu),
          theme.accent,
        ),
        2 => (
          "memory",
          d.stats.rss.map_or(NONE.to_string(), bytes),
          match d.stats.rss_start {
            Some(start) => format!(
              "peak {} · start {}",
              bytes(highest(&d.series.rss) as u64),
              bytes(start)
            ),
            None => "no samples yet".to_string(),
          },
          &d.series.rss,
          highest(&d.series.rss).max(1.0),
          theme.good,
        ),
        _ => (
          "tokens, running total",
          d.stats.tokens.map_or(NONE.to_string(), short_count),
          match (usage, d.stats.usage_on) {
            (Some(usage), _) => {
              let mut summary = format!(
                "{} in · {} out",
                short_count(usage.prompt_tokens),
                short_count(usage.completion_tokens)
              );
              if let Some(share) = usage.cached_percent() {
                summary.push_str(&format!(" · {share}% cached"));
              }
              summary
            }
            (None, true) => "not available yet".to_string(),
            (None, false) => "not set up, see [usage]".to_string(),
          },
          token_values,
          highest(token_values).max(1.0),
          theme.tokens,
        ),
      };
    c.put(x, inner.y, label, chart_width, c.dim());
    c.put_right(
      x + chart_width,
      inner.y,
      &now,
      Style::new().fg(colour).add_modifier(Modifier::BOLD),
    );
    c.bars(
      plot,
      &columns(values, d.slots, chart_width as usize),
      top,
      colour,
    );
    if values.is_empty() {
      // An empty chart still shows where its floor is.
      let rule = "▁".repeat(chart_width as usize);
      c.put(
        x,
        axis_y - 1,
        &rule,
        chart_width,
        Style::new().fg(theme.border),
      );
    }
    c.put(x, axis_y, &d.from_clock, chart_width / 2, c.dim());
    c.put_right(x + chart_width, axis_y, &d.to_clock, c.dim());
    c.put(x, axis_y + 1, &summary, chart_width, c.text());
  }
}

fn machine_line(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  let y = area.y;
  let mut at = area.x + 1;
  let room = |at: u16| area.right().saturating_sub(at + 1);
  match &view.machine {
    Some(machine) => {
      const GB: f64 = 1024.0 * 1024.0 * 1024.0;
      let mem = format!(
        "{:.1} of {:.0} GB",
        machine.mem_used as f64 / GB,
        machine.mem_total as f64 / GB
      );
      for (label, value) in [
        ("machine cpu", percent(machine.cpu)),
        (" · mem", mem),
        (" · agent processes", view.agent_processes.to_string()),
      ] {
        at += c.put(at, y, label, room(at), c.dim()) + 1;
        at += c.put(at, y, &value, room(at), c.text());
      }
    }
    None => {
      c.put(
        at,
        y,
        "machine cpu and memory: no sample yet",
        room(at),
        c.dim(),
      );
    }
  }
  let calls = match view.shim_calls {
    1 => "1 call".to_string(),
    n => format!("{n} calls"),
  };
  match view.shim_up_secs {
    Some(secs) => {
      let text = format!(" mcp shim up {} · {calls}", rough_span(secs));
      let right = c.put_right(area.right() - 1, y, &text, c.dim());
      c.put_right(right, y, "●", Style::new().fg(theme.good));
    }
    None => {
      c.put_right(area.right() - 1, y, "○ no mcp shim seen yet", c.dim());
    }
  }
}

fn key_hints(c: &mut Canvas<'_>, view: &View, area: Rect) {
  let theme = c.theme;
  c.fill(area, theme.bar);
  let x = area.x + 1;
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
  let mut at = x;
  for (key, label) in [
    ("↑↓", "select"),
    ("enter", "attach"),
    ("s", "change sort"),
    ("w", "time window"),
    ("esc", "dashboard"),
  ] {
    if at + (width(key) + width(label)) as u16 + 2 > area.right() {
      break;
    }
    at += c.put(at, area.y, key, 8, c.key()) + 1;
    at += c.put(at, area.y, label, 16, c.text()) + 3;
  }
}
