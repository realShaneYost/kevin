//! Snapshots of the dashboard, drawn from fixed sample data (the data of
//! docs/mockups/dashboard.svg) and compared with the text files in
//! tests/golden/.
//!
//! After a deliberate change to the layout, rewrite them with
//!   KEVIN_UPDATE_GOLDEN=1 cargo test --test render
//! and read the diff before committing it.

use std::path::PathBuf;

use kevin::manager::findings::Item;
use kevin::manager::sampler::Machine;
use kevin::manager::screen::Screen;
use kevin::manager::status::State;
use kevin::manager::telemetry::{Series, Stats, Window};
use kevin::manager::usage::{Spent, Sum, Usage};
use kevin::tui::attached::{self, Chip};
use kevin::tui::dashboard::{self, Detail, Modal, Row, View};
use kevin::tui::telemetry::{self, Sort, TableRow};
use kevin::tui::theme::Theme;
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier};

fn row(number: usize, name: &str, state: State, running_secs: u64, task_line: &str) -> Row {
  Row {
    number,
    name: name.to_string(),
    state,
    running_secs,
    task_line: task_line.to_string(),
  }
}

const MB: u64 = 1024 * 1024;

/// Ten minutes of output for the sample agent: busy for seven minutes,
/// then waiting for an answer. The highest bucket is 41 lines a minute.
fn uart_rate() -> Vec<f64> {
  (0..60)
    .map(|i| {
      if i < 41 {
        (15 + (i * 7) % 27) as f64
      } else {
        0.0
      }
    })
    .collect()
}

fn uart_stats() -> Stats {
  Stats {
    rate_now: 0.0,
    rate_peak: 41.0,
    lines_total: 1284,
    cpu: Some(3.0),
    rss: Some(212 * MB),
    cpu_peak: 64.0,
    cpu_avg: 21.0,
    rss_peak: 214 * MB,
    rss_start: Some(96 * MB),
    children: 0,
    samples: 354,
    // Token counts are off, as they are without `[usage]` in the config.
    tokens: None,
    usage: None,
    usage_on: false,
  }
}

/// What the sample agent has used, as an export file would report it.
fn uart_usage() -> Usage {
  Usage {
    model: Some("atlas-2".to_string()),
    effort: Some("high".to_string()),
    prompt_tokens: 2_412_000,
    completion_tokens: 31_400,
    cached_tokens: 2_122_000,
    acus: Some(1.82),
    model_calls: 47,
    tool_calls: 112,
    subagents: 0,
  }
}

fn with_usage(stats: &mut Stats) {
  stats.tokens = Some(uart_usage().tokens());
  stats.usage = Some(uart_usage());
  stats.usage_on = true;
}

/// What all agents used, as the ledger and the running agents would add up to.
fn spent() -> Spent {
  Spent {
    day: "2026-12-28".to_string(),
    today: Sum {
      acus: Some(14.2),
      tokens: 31_040_000,
      agents: 7,
    },
    month: Sum {
      acus: Some(212.4),
      tokens: 1_204_000_000,
      agents: 148,
    },
  }
}

fn sample() -> View {
  let screen = [
    "Read  src/telemetry/uart_task.c",
    "Read  src/hal/uart.h",
    "Found two timeouts: 50 ms in uart_task.c, 200 ms in uart.h.",
    "The task uses the 50 ms one. The HAL default is never overridden.",
    "",
    "Which one is intended? I can align both to 50 ms, or make the task use the HAL default of 200 ms.",
    "? waiting for input",
    "",
    "",
  ];
  let finding = |name: &str, clock: &str, summary: &str| Item {
    file_name: name.to_string(),
    clock: clock.to_string(),
    summary: summary.to_string(),
  };
  View {
    vault: "~/notes".to_string(),
    // Display order: the agent that needs input first, then the newest first.
    rows: vec![
      row(2, "uart-timeout", State::NeedsInput, 708, "Trace the UART timeout in the telemetry task"),
      row(1, "journal-cleanup", State::Working, 252, "Clean up the Dec 22 daily note"),
      row(3, "doc-survey", State::Quiet, 65, "Survey the Qt model/view notes for gaps"),
      row(4, "build-flags", State::Closed, 451, "Compare build flags across targets"),
      row(5, "test-triage", State::Exited, 560, "Triage the failing unit tests"),
    ],
    selected: Some(0),
    findings_dir: "~/notes/agents/findings/".to_string(),
    findings: vec![
      finding("2026-12-28-build-flags.md", "17:42", "Debug and release differ only in the -O level and one LTO flag."),
      finding("2026-12-28-test-triage.md", "16:10", "3 of 4 failures share one stale fixture. One is a real regression."),
      finding("2026-12-28-notes-index.md", "14:55", "Rebuilt the project index. 6 dead links listed."),
    ],
    detail: Some(Detail {
      name: "uart-timeout".to_string(),
      state: State::NeedsInput,
      alive: true,
      running_secs: 708,
      task: "Trace the UART timeout in the telemetry task. Find where the timeout is set and whether both values are used.".to_string(),
      started_clock: "17:54".to_string(),
      pid: Some(48213),
      cwd: "~/notes".to_string(),
      claims: vec!["projects/telemetry/uart.md".to_string()],
      note: None,
      last_output_secs: 190,
      waiting_secs: Some(190),
      stats: uart_stats(),
      rate: uart_rate(),
      screen: screen.iter().map(|l| (l.to_string(), l.starts_with('?'))).collect(),
    }),
    shim_up_secs: Some(6 * 3600 + 42 * 60),
    shim_calls: 14,
    socket: "~/.kevin/kevin.sock".to_string(),
    notice: None,
    closing: false,
    modal: None,
    spent: None,
  }
}

fn draw(view: &View, cols: u16, rows: u16) -> Buffer {
  let mut buf = Buffer::empty(Rect::new(0, 0, cols, rows));
  dashboard::render(view, &Theme::nord(true), &mut buf);
  buf
}

fn text_of(buf: &Buffer) -> String {
  let area = *buf.area();
  let mut out = String::new();
  for y in 0..area.height {
    let mut line = String::new();
    // The cell after a wide character belongs to it.
    let mut skip = 0;
    for x in 0..area.width {
      if skip > 0 {
        skip -= 1;
        continue;
      }
      let symbol = buf[(x, y)].symbol();
      skip = kevin::tui::text::width(symbol).saturating_sub(1);
      line.push_str(symbol);
    }
    out.push_str(line.trim_end());
    out.push('\n');
  }
  out
}

fn check(name: &str, buf: &Buffer) {
  let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    .join("tests/golden")
    .join(name);
  let actual = text_of(buf);
  if std::env::var_os("KEVIN_UPDATE_GOLDEN").is_some() {
    std::fs::write(&path, &actual).expect("write the golden file");
    return;
  }
  let expected = std::fs::read_to_string(&path).unwrap_or_default();
  if expected != actual {
    let first = expected
      .lines()
      .zip(actual.lines())
      .position(|(a, b)| a != b);
    panic!(
      "{name} differs from tests/golden/{name} (first different line: {first:?}).\n\
       Run KEVIN_UPDATE_GOLDEN=1 cargo test --test render if the change is intended.\n--- drawn now ---\n{actual}"
    );
  }
}

#[test]
fn dashboard_160x45() {
  check("dashboard_160x45.txt", &draw(&sample(), 160, 45));
}

#[test]
fn dashboard_100x28() {
  // Under 140 columns the Findings box is dropped.
  let buf = draw(&sample(), 100, 28);
  assert!(!text_of(&buf).contains("Findings"));
  check("dashboard_100x28.txt", &buf);
}

#[test]
fn dashboard_empty() {
  let view = View {
    vault: "~/notes".to_string(),
    findings_dir: "~/notes/agents/findings/".to_string(),
    socket: "~/.kevin/kevin.sock".to_string(),
    ..View::default()
  };
  check("dashboard_empty_140x36.txt", &draw(&view, 140, 36));
}

#[test]
fn dashboard_with_a_finished_agent_and_a_dialog() {
  let mut view = sample();
  view.selected = Some(4);
  view.detail = Some(Detail {
    name: "test-triage".to_string(),
    state: State::Exited,
    alive: false,
    running_secs: 560,
    task: "Triage the failing unit tests".to_string(),
    started_clock: "16:01".to_string(),
    pid: Some(47001),
    cwd: "~/notes".to_string(),
    claims: vec![],
    note: Some("exit code 3".to_string()),
    last_output_secs: 4,
    waiting_secs: None,
    stats: Stats {
      rate_peak: 30.0,
      cpu_peak: 80.0,
      rss_peak: 655 * MB,
      samples: 200,
      lines_total: 900,
      ..Stats::default()
    },
    rate: vec![12.0, 30.0, 6.0, 0.0],
    screen: vec![],
  });
  view.shim_up_secs = None;
  view.shim_calls = 1;
  view.modal = Some(Modal::Confirm {
    title: "Close agent".to_string(),
    lines: vec![
      "uart-timeout has not finished. Close it anyway?".to_string(),
      String::new(),
      "y close    n keep it running".to_string(),
    ],
  });
  check("dashboard_dialog_160x45.txt", &draw(&view, 160, 45));
}

#[test]
fn a_long_list_scrolls_to_the_selection() {
  let mut view = sample();
  view.rows = (1..=12)
    .map(|n| {
      row(
        n,
        &format!("agent-{n}"),
        State::Working,
        60 * n as u64,
        "Some task",
      )
    })
    .collect();
  view.selected = Some(11);
  let text = text_of(&draw(&view, 100, 28));
  assert!(text.contains("agent-12"), "{text}");
  assert!(!text.contains("agent-1 "), "{text}");
  assert!(text.contains("more ↑"), "{text}");
  view.selected = Some(0);
  let text = text_of(&draw(&view, 100, 28));
  assert!(
    text.contains("agent-1 ") && !text.contains("agent-12") && text.contains("more ↓"),
    "{text}"
  );
}

#[test]
fn a_small_pane_gets_one_line() {
  for (cols, rows) in [(99, 28), (100, 27), (40, 10), (1, 1)] {
    let text = text_of(&draw(&sample(), cols, rows));
    let want: String = "kevin: pane too small"
      .chars()
      .take(cols as usize)
      .collect();
    assert!(text.starts_with(&want), "{cols}x{rows}: {text}");
    assert!(!text.contains("Agents"), "{cols}x{rows}");
  }
}

#[test]
fn nothing_is_drawn_outside_any_size() {
  // No size may panic.
  for cols in [100, 101, 120, 139, 140, 141, 200, 300] {
    for rows in [28, 29, 35, 36, 45, 80] {
      let _ = draw(&sample(), cols, rows);
      let mut view = sample();
      view.modal = Some(Modal::Pager {
        title: "f.md".to_string(),
        lines: vec!["# Title".to_string(); 200],
        offset: 190,
      });
      let _ = draw(&view, cols, rows);
      view.modal = Some(Modal::Input {
        title: "New agent".to_string(),
        text: "x".repeat(500),
        hint: "hint".to_string(),
      });
      let _ = draw(&view, cols, rows);
    }
  }
}

/// State is never shown by colour alone, but the colours must be right too.
#[test]
fn state_colours() {
  let theme = Theme::nord(true);
  let buf = draw(&sample(), 160, 45);
  let colour_of = |needle: &str| -> Color {
    let text = text_of(&buf);
    let (y, line) = text
      .lines()
      .enumerate()
      .find(|(_, l)| l.contains(needle))
      .expect(needle);
    let x = line[..line.find(needle).unwrap()].chars().count();
    buf[(x as u16, y as u16)].fg
  };
  assert_eq!(colour_of("▲ 2 uart-timeout"), theme.warn);
  assert_eq!(colour_of("● 1 journal-cleanup"), theme.accent);
  assert_eq!(colour_of("✓ 4 build-flags"), theme.good);
  assert_eq!(colour_of("✗ 5 test-triage"), theme.bad);
  assert_eq!(colour_of("? waiting for input"), theme.warn);
  // The selected row has its own background.
  let text = text_of(&buf);
  let y = text
    .lines()
    .position(|l| l.contains("▲ 2 uart-timeout"))
    .unwrap();
  assert_eq!(buf[(5, y as u16)].bg, theme.selected);
  assert_eq!(buf[(5, y as u16 + 4)].bg, theme.bg);
}

// ---------------------------------------------------------------------------
// The attached view (docs/mockups/attached.svg)

/// A terminal screen like the mockup's: what an agent CLI draws when it
/// asks a question. The cursor ends in the prompt box.
fn agent_screen(rows: u16, cols: u16) -> Screen {
  let mut screen = Screen::new(rows, cols, 0);
  let at = |row: u16, col: u16| format!("\x1b[{row};{col}H");
  let mut out = String::from("\x1b[?1049h\x1b[2J");
  out += &at(2, 3);
  out +=
    "\x1b[2m›\x1b[0m Trace the UART timeout in the telemetry task. Find where the timeout is set";
  out += &at(4, 3);
  out += "\x1b[32m✓\x1b[0m \x1b[2mRead\x1b[0m src/telemetry/uart_task.c";
  out += &at(5, 3);
  out += "\x1b[32m✓\x1b[0m \x1b[2mRead\x1b[0m src/hal/uart.h";
  out += &at(7, 3);
  out += "I found two timeouts that are meant to describe the same wait.";
  out += &at(8, 3);
  out += "\x1b[48;5;236m uart_task.c:88  \x1b[38;2;129;161;193m#define\x1b[39m TLM_UART_TIMEOUT_MS \x1b[33m50\x1b[39m  \x1b[0m";
  out += &at(10, 3);
  out += "\x1b[1;33m▲ Which one is intended?\x1b[0m";
  out += &at(11, 3);
  out += "\x1b[36m1\x1b[0m Align both to 50 ms";
  out += &at(12, 3);
  out += "\x1b[36m2\x1b[0m Make the task use the HAL default of 200 ms";
  out += &at(13, 3);
  out += "\x1b[3mnote\x1b[0m \x1b[4mlink\x1b[0m \x1b[7m inverse \x1b[0m 日本語 é";
  // The prompt box, three rows above the bottom.
  let width = cols as usize - 4;
  out += &at(rows - 3, 3);
  out += &format!("\x1b[36m╭{}╮", "─".repeat(width - 2));
  out += &at(rows - 2, 3);
  out += &format!("│{}│", " ".repeat(width - 2));
  out += &at(rows - 1, 3);
  out += &format!("╰{}╯\x1b[0m", "─".repeat(width - 2));
  out += &at(rows - 2, 5);
  out += "› 3, and note which callers still rely on the default ";
  screen.feed(out.as_bytes());
  screen
}

fn chips(current: usize) -> Vec<Chip> {
  [
    (1, "journal-cleanup", State::Working),
    (2, "uart-timeout", State::NeedsInput),
    (3, "doc-survey", State::Working),
    (4, "build-flags", State::Closed),
    (5, "test-triage", State::Exited),
  ]
  .into_iter()
  .map(|(number, name, state)| Chip {
    number,
    name: name.to_string(),
    state,
    current: number == current,
  })
  .collect()
}

fn attached_sample(screen: &Screen) -> attached::View<'_> {
  let (screen, after) = screen.shown(false);
  attached::View {
    detach_key: "ctrl-]".to_string(),
    name: "uart-timeout".to_string(),
    state: State::NeedsInput,
    alive: true,
    note: None,
    running_secs: 708,
    chips: chips(2),
    screen,
    after,
  }
}

fn draw_attached(view: &attached::View<'_>, cols: u16, rows: u16) -> (Buffer, Option<(u16, u16)>) {
  let mut buf = Buffer::empty(Rect::new(0, 0, cols, rows));
  let cursor = attached::render(view, &Theme::nord(true), &mut buf);
  (buf, cursor)
}

#[test]
fn attached_160x45() {
  let screen = agent_screen(43, 160);
  let (buf, cursor) = draw_attached(&attached_sample(&screen), 160, 45);
  check("attached_160x45.txt", &buf);
  // The cursor is where the agent has it: in the prompt box, after the text.
  // Row 41 of the agent's screen is row 42 of the pane, under the top bar.
  let text = text_of(&buf);
  let line = text.lines().nth(41).unwrap();
  let end = line.find("the default").unwrap() + "the default ".len();
  let column = line[..end].chars().count() as u16;
  assert_eq!(cursor, Some((column, 41)), "{line}");
}

#[test]
fn attached_100x28() {
  let screen = agent_screen(26, 100);
  let (buf, _) = draw_attached(&attached_sample(&screen), 100, 28);
  check("attached_100x28.txt", &buf);
}

/// A finished agent: its last full-screen view, what it printed on the way
/// out, no cursor, and bars that say it is read only.
#[test]
fn attached_finished() {
  let mut screen = agent_screen(34, 140);
  screen
    .feed(b"\x1b[?1049l\x1b[?25herror: lost the connection to the model\r\ntry again later\r\n");
  let (shown, after) = screen.shown(true);
  assert_eq!(
    after,
    ["error: lost the connection to the model", "try again later"]
  );
  let view = attached::View {
    name: "test-triage".to_string(),
    state: State::Exited,
    alive: false,
    note: Some("exit code 1".to_string()),
    chips: chips(5),
    screen: shown,
    after,
    ..attached_sample(&screen)
  };
  let (buf, cursor) = draw_attached(&view, 140, 36);
  check("attached_finished_140x36.txt", &buf);
  assert_eq!(cursor, None);
  let text = text_of(&buf);
  assert!(text.contains("✗ exited · exit code 1"), "{text}");
  assert!(text.contains("finished, read only"), "{text}");
  // While it runs, only the live screen is shown.
  assert!(screen.shown(false).1.is_empty());
}

#[test]
fn an_agent_that_hides_its_cursor_gets_none() {
  let mut screen = agent_screen(43, 160);
  screen.feed(b"\x1b[?25l");
  let (_, cursor) = draw_attached(&attached_sample(&screen), 160, 45);
  assert_eq!(cursor, None);
}

/// The agent's screen is painted cell for cell: its colours and attributes
/// pass through, and its default colours become the theme's.
#[test]
fn attached_cells_keep_their_colours() {
  let theme = Theme::nord(true);
  let screen = agent_screen(43, 160);
  let (buf, _) = draw_attached(&attached_sample(&screen), 160, 45);
  let text = text_of(&buf);
  let cell_at = |needle: &str| {
    let (y, line) = text
      .lines()
      .enumerate()
      .find(|(_, l)| l.contains(needle))
      .unwrap_or_else(|| panic!("{needle} is not on the screen:\n{text}"));
    // Columns, counting a wide character as two.
    let x: usize = kevin::tui::text::width(&line[..line.find(needle).unwrap()]);
    &buf[(x as u16, y as u16)]
  };
  // Default colours take the theme's.
  let plain = cell_at("I found two timeouts");
  assert_eq!((plain.fg, plain.bg), (theme.text, theme.bg));
  assert!(plain.modifier.is_empty());
  // Colours by number and by value pass through.
  assert_eq!(cell_at("✓ Read src/hal").fg, Color::Indexed(2));
  assert_eq!(cell_at("uart_task.c:88").bg, Color::Indexed(236));
  assert_eq!(cell_at("#define").fg, Color::Rgb(129, 161, 193));
  assert_eq!(cell_at("#define").bg, Color::Indexed(236));
  let question = cell_at("▲ Which one");
  assert_eq!(question.fg, Color::Indexed(3));
  assert!(question.modifier.contains(Modifier::BOLD));
  assert!(cell_at("Read src/hal").modifier.contains(Modifier::DIM));
  assert!(cell_at("note").modifier.contains(Modifier::ITALIC));
  assert!(cell_at("link").modifier.contains(Modifier::UNDERLINED));
  assert!(cell_at("inverse").modifier.contains(Modifier::REVERSED));
  // A wide character takes two cells. The second stays blank.
  let wide = cell_at("日本語");
  assert_eq!(wide.symbol(), "日");
  let line = text.lines().find(|l| l.contains("日本語")).unwrap();
  let x = kevin::tui::text::width(&line[..line.find("日本語").unwrap()]) as u16;
  let y = text.lines().position(|l| l.contains("日本語")).unwrap() as u16;
  assert_eq!(buf[(x + 1, y)].symbol(), " ");
  assert_eq!(buf[(x + 2, y)].symbol(), "本");

  // The bars: the attached agent's chip is highlighted, the hint names the keys.
  let last = text.lines().last().unwrap();
  assert!(last.contains("2 uart-timeout ▲"), "{last}");
  assert!(last.ends_with("ctrl-] then 1-5 to jump"), "{last}");
  let y = buf.area().height - 1;
  let x = last[..last.find("2 uart-timeout").unwrap()].chars().count() as u16;
  assert_eq!(buf[(x, y)].bg, theme.selected);
  assert_eq!(buf[(1, y)].bg, theme.bar);
  let top = text.lines().next().unwrap();
  assert!(
    top.starts_with(" ctrl-] dashboard  │  uart-timeout  ▲ needs input  11:48"),
    "{top}"
  );
  assert!(top.ends_with("agent 2 of 5"), "{top}");

  // Without 24-bit colour an agent's RGB colour becomes one of the 256.
  let mut buf = Buffer::empty(Rect::new(0, 0, 160, 45));
  attached::render(&attached_sample(&screen), &Theme::nord(false), &mut buf);
  let y = text.lines().position(|l| l.contains("#define")).unwrap();
  let line = text.lines().nth(y).unwrap();
  let x = line[..line.find("#define").unwrap()].chars().count();
  assert!(matches!(buf[(x as u16, y as u16)].fg, Color::Indexed(_)));
}

#[test]
fn the_attached_view_fits_any_size() {
  // A screen that is larger or smaller than the pane is cut, not drawn outside.
  let many: Vec<Chip> = (1..=12)
    .map(|number| Chip {
      number,
      name: format!("a-rather-long-agent-name-{number}"),
      state: State::Working,
      current: number == 12,
    })
    .collect();
  for (screen_rows, screen_cols) in [(43, 160), (10, 30), (90, 300)] {
    let screen = agent_screen(screen_rows, screen_cols);
    for cols in [100, 101, 139, 160, 300] {
      for rows in [28, 29, 45, 80] {
        let mut view = attached_sample(&screen);
        let _ = draw_attached(&view, cols, rows);
        view.chips = many.clone();
        view.after = vec!["a line".to_string(); 100];
        view.alive = false;
        let (buf, cursor) = draw_attached(&view, cols, rows);
        assert_eq!(cursor, None);
        assert!(text_of(&buf).lines().last().unwrap().contains("read only"));
      }
    }
  }
  // Too small for any layout: the one line, as on the dashboard.
  let screen = agent_screen(43, 160);
  let (buf, cursor) = draw_attached(&attached_sample(&screen), 99, 28);
  assert!(text_of(&buf).starts_with("kevin: pane too small (99x28)"));
  assert_eq!(cursor, None);
}

// ---------------------------------------------------------------------------
#[test]
fn token_counts_on_the_dashboard() {
  let mut view = sample();
  with_usage(&mut view.detail.as_mut().unwrap().stats);
  view.spent = Some(spent());
  let buf = draw(&view, 160, 45);
  check("dashboard_usage_160x45.txt", &buf);
  let text = text_of(&buf);
  // What the agent used and what that was for, with the totals next to it.
  for part in [
    "last output   waiting on you      this agent                     all agents today   this month",
    "3:10 ago      3:10                1.82 ACUs                      14.2 ACUs          212 ACUs",
    "▲ needs an answer   for 2.4M tokens · 88% cached   for 31.0M tokens   for 1.2B tokens",
    "cpu 3% · mem 212 MB · output 0 lines/min · model atlas-2 · effort high",
    "t full telemetry",
  ] {
    assert!(text.contains(part), "{part:?} is missing:\n{text}");
  }
  // The bars are in the telemetry view only.
  assert!(!text.contains("output rate"), "{text}");
  let big = buf.cell((57 + 36, 13)).unwrap();
  assert_eq!(big.symbol(), "1");
  assert!(
    big.modifier.contains(Modifier::BOLD),
    "the cost is a large number"
  );

  // In a narrow pane the day's total has no room as a column. It is on
  // the last line then, where the hint and the smaller figures make room.
  let narrow = draw(&view, 100, 28);
  check("dashboard_usage_100x28.txt", &narrow);
  let narrow = text_of(&narrow);
  assert!(
    narrow.contains("│ today 14.2 ACUs · cpu 3% · mem 212 MB · model atlas-2 "),
    "{narrow}"
  );
  assert!(narrow.contains("for 2.4M tokens "), "{narrow}");
  assert!(!narrow.contains("all agents today"), "{narrow}");
  assert!(!narrow.contains("full telemetry"), "{narrow}");

  // An agent that does not wait on the user leaves that room to the total.
  let mut quiet = view.clone();
  let d = quiet.detail.as_mut().unwrap();
  d.state = State::Quiet;
  d.waiting_secs = None;
  let text = text_of(&draw(&quiet, 100, 28));
  for part in [
    "last output      this agent           all agents today",
    "◌ no change      for 2.4M tokens      for 31.0M tokens",
    "│ cpu 3% · mem 212 MB · model atlas-2 ",
  ] {
    assert!(text.contains(part), "{part:?} is missing:\n{text}");
  }
  let text = text_of(&draw(&quiet, 160, 45));
  assert!(
    text.contains("◌ screen is not changing     for 2.4M tokens · 88% cached"),
    "{text}"
  );

  // Before the agent's first turn is over there is nothing to show.
  let mut early = view.clone();
  let stats = &mut early.detail.as_mut().unwrap().stats;
  (stats.usage, stats.tokens) = (None, None);
  early.spent = Some(Spent::default());
  let text = text_of(&draw(&early, 160, 45));
  for part in [
    "not available yet",
    "after its first turn",
    "0 agents",
    "cpu 3% · mem 212 MB · output 0 lines/min ",
  ] {
    assert!(text.contains(part), "{part:?} is missing:\n{text}");
  }
  let text = text_of(&draw(&early, 100, 28));
  assert!(!text.contains("today"), "{text}");

  // An export file without a cost figure: the tokens are the number.
  let mut free = view.clone();
  let stats = &mut free.detail.as_mut().unwrap().stats;
  stats.usage.as_mut().unwrap().acus = None;
  let totals = free.spent.as_mut().unwrap();
  (totals.today.acus, totals.month.acus) = (None, None);
  let text = text_of(&draw(&free, 160, 45));
  for part in [
    "2.4M tokens ",
    "88% cached ",
    "31.0M tokens ",
    "7 agents ",
    "1.2B tokens ",
    "148 agents ",
  ] {
    assert!(text.contains(part), "{part:?} is missing:\n{text}");
  }
  assert!(!text.contains("ACUs"), "{text}");

  // With no agent in the list the totals are still there.
  let mut empty = view.clone();
  (empty.rows, empty.selected, empty.detail) = (Vec::new(), None, None);
  let text = text_of(&draw(&empty, 160, 45));
  for part in [
    "all agents today",
    "for 31.0M tokens · 7 agents",
    "for 1.2B tokens · 148 agents",
  ] {
    assert!(text.contains(part), "{part:?} is missing:\n{text}");
  }
  assert!(!text.contains("this agent"), "{text}");

  // An agent that was started without an export file shows how much it prints.
  let mut off = sample();
  off.detail.as_mut().unwrap().stats.usage_on = false;
  let text = text_of(&draw(&off, 160, 45));
  assert!(text.contains("tokens not set up"), "{text}");
  assert!(text.contains("output rate, last 10 min"), "{text}");
}

// The telemetry view (docs/mockups/telemetry.svg)

fn telemetry_row(name: &str, state: State, last_output_secs: u64) -> TableRow {
  TableRow {
    name: name.to_string(),
    state,
    alive: true,
    ended_clock: None,
    last_output_secs,
    waiting_secs: None,
    findings_file: format!("2026-12-28-{name}.md"),
    stats: Stats::default(),
    series: Series::default(),
  }
}

/// Sixty values that rise towards the end, like an agent that got busy.
fn rising(from: f64, to: f64, start: usize) -> Vec<f64> {
  (0..60)
    .map(|i| {
      if i < start {
        from
      } else {
        from + (to - from) * (i - start + 1) as f64 / (60 - start) as f64
      }
    })
    .collect()
}

fn telemetry_sample() -> telemetry::View {
  let uart = TableRow {
    waiting_secs: Some(190),
    stats: uart_stats(),
    series: Series {
      rate: uart_rate(),
      cpu: (0..60)
        .map(|i| {
          if i < 41 {
            (10 + (i * 11) % 50) as f64
          } else {
            3.0
          }
        })
        .collect(),
      rss: rising(96.0 * MB as f64, 212.0 * MB as f64, 0),
      secs: 600,
      ..Series::default()
    },
    ..telemetry_row("uart-timeout", State::NeedsInput, 190)
  };
  let journal = TableRow {
    stats: Stats {
      rate_now: 36.0,
      rate_peak: 36.0,
      lines_total: 310,
      cpu: Some(12.0),
      rss: Some(188 * MB),
      cpu_peak: 14.0,
      rss_peak: 188 * MB,
      rss_start: Some(90 * MB),
      children: 1,
      samples: 120,
      ..Stats::default()
    },
    series: Series {
      rate: rising(0.0, 36.0, 36)[35..].to_vec(),
      cpu: rising(1.0, 12.0, 40)[35..].to_vec(),
      rss: rising(90.0 * MB as f64, 188.0 * MB as f64, 30)[35..].to_vec(),
      secs: 250,
      ..Series::default()
    },
    ..telemetry_row("journal-cleanup", State::Working, 2)
  };
  let survey = TableRow {
    stats: Stats {
      lines_total: 96,
      cpu: Some(6.0),
      rss: Some(164 * MB),
      rss_peak: 164 * MB,
      samples: 30,
      ..Stats::default()
    },
    series: Series {
      rate: vec![0.0, 0.0, 0.0, 0.0, 12.0, 30.0, 18.0],
      cpu: vec![1.0, 1.0, 1.0, 2.0, 3.0, 8.0, 6.0],
      rss: vec![120.0, 121.0, 122.0, 130.0, 150.0, 160.0, 164.0]
        .into_iter()
        .map(|mb| mb * MB as f64)
        .collect(),
      secs: 70,
      ..Series::default()
    },
    ..telemetry_row("doc-survey", State::Quiet, 24)
  };
  let finished = |name: &str, state: State, clock: &str, peak_mb: u64| TableRow {
    alive: false,
    ended_clock: Some(clock.to_string()),
    stats: Stats {
      rss_peak: peak_mb * MB,
      cpu_peak: 80.0,
      samples: 200,
      lines_total: 900,
      ..Stats::default()
    },
    ..telemetry_row(name, state, 0)
  };
  // Since the start, in whole minutes: twelve of them.
  let minutes = |values: [f64; 12]| values.to_vec();
  telemetry::View {
    rows: vec![
      uart.clone(),
      journal,
      survey,
      finished("build-flags", State::Closed, "17:42", 240),
      finished("test-triage", State::Exited, "16:10", 655),
    ],
    selected: Some(0),
    sort: Sort::Waiting,
    detail: Some(telemetry::Detail {
      name: "uart-timeout".to_string(),
      alive: true,
      window: Window::SinceStart,
      slots: 12,
      series: Series {
        rate: minutes([
          20.0, 28.0, 35.0, 41.0, 38.0, 30.0, 33.0, 25.0, 8.0, 0.0, 0.0, 0.0,
        ]),
        cpu: minutes([
          20.0, 35.0, 30.0, 55.0, 48.0, 64.0, 40.0, 30.0, 8.0, 3.0, 3.0, 3.0,
        ]),
        rss: minutes([
          96.0, 110.0, 125.0, 140.0, 160.0, 175.0, 190.0, 205.0, 214.0, 212.0, 212.0, 212.0,
        ])
        .into_iter()
        .map(|mb| mb * MB as f64)
        .collect(),
        secs: 708,
        ..Series::default()
      },
      from_clock: "17:54".to_string(),
      to_clock: "now".to_string(),
      stats: uart_stats(),
      running_secs: 708,
      last_output_secs: 190,
      waiting_secs: Some(190),
      pid: Some(48213),
    }),
    machine: Some(Machine {
      cpu: 18.0,
      mem_used: 6550 * MB,
      mem_total: 16 * 1024 * MB,
    }),
    agent_processes: 4,
    shim_up_secs: Some(6 * 3600 + 42 * 60),
    shim_calls: 14,
    notice: None,
  }
}

fn draw_telemetry(view: &telemetry::View, cols: u16, rows: u16) -> Buffer {
  let mut buf = Buffer::empty(Rect::new(0, 0, cols, rows));
  telemetry::render(view, &Theme::nord(true), &mut buf);
  buf
}

#[test]
fn telemetry_160x45() {
  check(
    "telemetry_160x45.txt",
    &draw_telemetry(&telemetry_sample(), 160, 45),
  );
}

#[test]
fn telemetry_100x28() {
  check(
    "telemetry_100x28.txt",
    &draw_telemetry(&telemetry_sample(), 100, 28),
  );
}

/// Another sort, another window, and a finished agent highlighted.
#[test]
fn telemetry_of_a_finished_agent() {
  let mut view = telemetry_sample();
  view.sort = Sort::Name;
  view.selected = Some(4);
  let detail = view.detail.as_mut().unwrap();
  detail.name = "test-triage".to_string();
  detail.alive = false;
  detail.window = Window::Hour;
  detail.slots = 360;
  // It ran for nine minutes and twenty seconds, so its values fill only
  // the right end of an hour.
  detail.series = Series {
    rate: (0..56).map(|i| (6 + (i * 5) % 31) as f64).collect(),
    cpu: (0..56).map(|i| (20 + (i * 13) % 60) as f64).collect(),
    rss: rising(120.0 * MB as f64, 655.0 * MB as f64, 0)[4..].to_vec(),
    secs: 560,
    ..Series::default()
  };
  detail.to_clock = "16:10".to_string();
  detail.from_clock = "15:10".to_string();
  detail.waiting_secs = None;
  detail.running_secs = 560;
  detail.stats = Stats {
    rss_start: Some(120 * MB),
    ..view.rows[4].stats.clone()
  };
  let buf = draw_telemetry(&view, 140, 36);
  check("telemetry_finished_140x36.txt", &buf);
  let text = text_of(&buf);
  assert!(text.contains("sorted by name"), "{text}");
  assert!(text.contains("test-triage, last hour"), "{text}");
  assert!(text.contains("exited 16:10"), "{text}");
  assert!(text.contains("2026-12-28-test-triage.md"), "{text}");
  assert!(text.contains("peak 655 MB"), "{text}");
}

#[test]
fn token_counts_in_the_telemetry_view() {
  let theme = Theme::nord(true);
  let mut view = telemetry_sample();
  with_usage(&mut view.rows[0].stats);
  let detail = view.detail.as_mut().unwrap();
  with_usage(&mut detail.stats);
  // The total after each of the twelve minutes. Nothing is known in the first.
  detail.series.tokens = [
    0.0, 0.12, 0.31, 0.55, 0.84, 1.10, 1.42, 1.75, 2.05, 2.30, 2.44, 2.4434,
  ]
  .iter()
  .map(|millions| millions * 1e6)
  .collect();

  let buf = draw_telemetry(&view, 160, 45);
  check("telemetry_usage_160x45.txt", &buf);
  let text = text_of(&buf);
  for want in [
    "tokens, running total",
    "2.4M in · 31.4k out · 88% cached",
    "acus",
    "1.82",
    "atlas-2",
    "effort",
    "high",
    "model calls",
    "47",
    // Of the facts about the process, only the pid had to go at this width.
    "child processes",
    "1,284 lines",
  ] {
    assert!(text.contains(want), "{want:?} is missing:\n{text}");
  }
  assert!(!text.contains("not available yet"), "{text}");
  assert!(!text.contains("48213"), "{text}");
  // The chart is drawn in the tokens colour, under its label.
  let lines: Vec<&str> = text.lines().collect();
  let y = lines
    .iter()
    .position(|l| l.contains("tokens, running total"))
    .unwrap();
  let x = lines[y][..lines[y].find("tokens, running total").unwrap()]
    .chars()
    .count() as u16;
  let bar = (y as u16 + 1..buf.area().height)
    .map(|row| &buf[(x + 30, row)])
    .find(|cell| "▁▂▃▄▅▆▇█".contains(cell.symbol()))
    .expect("a bar in the tokens chart");
  assert_eq!(bar.fg, theme.tokens);
  // The table's column, at the right end of the highlighted row.
  let row = lines.iter().find(|l| l.contains("▲ uart-timeout")).unwrap();
  assert!(row.trim_end_matches(['│', ' ']).ends_with("2.4M"), "{row}");

  // A narrow pane has no tokens chart. The row of facts shows what was
  // used, and the facts about the process make room.
  let buf = draw_telemetry(&view, 100, 28);
  check("telemetry_usage_100x28.txt", &buf);
  let narrow = text_of(&buf);
  for want in ["tokens in/out", "2.4M / 31.4k", "acus", "1.82", "atlas-2"] {
    assert!(narrow.contains(want), "{want:?} is missing:\n{narrow}");
  }
  for gone in ["tokens, running total", "output total", "48213", "effort"] {
    assert!(!narrow.contains(gone), "{gone:?} is still there:\n{narrow}");
  }

  // An agent started without an export file.
  let mut off = telemetry_sample();
  off.detail.as_mut().unwrap().stats.usage_on = false;
  let text = text_of(&draw_telemetry(&off, 160, 45));
  assert!(text.contains("not set up, see [usage]"), "{text}");

  // One that was asked for the file and has not finished a turn.
  let mut early = telemetry_sample();
  early.detail.as_mut().unwrap().stats.usage_on = true;
  let text = text_of(&draw_telemetry(&early, 160, 45));
  assert!(text.contains("not available yet"), "{text}");
  assert!(!text.contains("not set up"), "{text}");
}

#[test]
fn telemetry_with_no_agents() {
  let view = telemetry::View {
    rows: Vec::new(),
    selected: None,
    sort: Sort::Cpu,
    detail: None,
    machine: None,
    agent_processes: 0,
    shim_up_secs: None,
    shim_calls: 0,
    notice: None,
  };
  let text = text_of(&draw_telemetry(&view, 120, 30));
  for want in [
    "esc dashboard  │  telemetry  sorted by cpu",
    "no agents",
    "All agents (0)",
    "No agents yet.",
    "No agent selected",
    "machine cpu and memory: no sample yet",
    "○ no mcp shim seen yet",
    "esc dashboard",
  ] {
    assert!(text.contains(want), "{want:?} is missing:\n{text}");
  }
}

#[test]
fn telemetry_colours_and_facts() {
  let theme = Theme::nord(true);
  let buf = draw_telemetry(&telemetry_sample(), 160, 45);
  let text = text_of(&buf);
  let lines: Vec<&str> = text.lines().collect();
  let find = |needle: &str| -> (u16, u16) {
    let y = lines
      .iter()
      .position(|l| l.contains(needle))
      .unwrap_or_else(|| panic!("{needle:?} is not drawn:\n{text}"));
    let x = lines[y][..lines[y].find(needle).unwrap()].chars().count();
    (x as u16, y as u16)
  };
  // The highlighted row, and the waiting time in the warning colour.
  let (x, y) = find("uart-timeout");
  assert_eq!(buf[(x, y)].bg, theme.selected);
  assert_eq!(buf[(x, y + 1)].bg, theme.bg);
  let state = lines[y as usize].find("needs input").unwrap();
  let x = lines[y as usize][..state].chars().count() as u16;
  assert_eq!(buf[(x, y)].fg, theme.warn);
  // Each chart has its own colour: output, cpu, memory.
  let chart_colour = |label: &str| {
    let (x, y) = find(label);
    // The bars start under the label and end at the time axis.
    (y + 1..buf.area().height)
      .map(|row| &buf[(x + 20, row)])
      .find(|cell| "▁▂▃▄▅▆▇█".contains(cell.symbol()))
      .map(|cell| cell.fg)
  };
  assert_eq!(chart_colour("output, lines/min  "), Some(theme.title));
  assert_eq!(
    chart_colour("cpu, with child processes"),
    Some(theme.accent)
  );
  assert_eq!(chart_colour("memory"), Some(theme.good));
  // Token counts are off. The chart is there and says so.
  assert!(text.contains("tokens, running total"), "{text}");
  assert!(text.contains("not set up, see [usage]"), "{text}");
  for want in [
    "uart-timeout, since start (11:48)",
    "peak 41 · avg 22 lines/min",
    "peak 64% · avg 28%",
    "peak 214 MB · start 96 MB",
    "1,284 lines",
    "48213",
    "machine cpu 18% · mem 6.4 of 16 GB · agent processes 4",
    "● mcp shim up 6h 42m · 14 calls",
    "done 17:42",
    "peak 240 MB",
    "17:54",
  ] {
    assert!(text.contains(want), "{want:?} is missing:\n{text}");
  }

  // The dashboard's box: the rate bars, and the line of plain numbers.
  let buf = draw(&sample(), 160, 45);
  let text = text_of(&buf);
  assert!(text.contains("output rate, last 10 min"), "{text}");
  assert!(text.contains("0 lines/min now · peak 41"), "{text}");
  // A narrow pane drops the label before it drops the unit.
  let narrow = text_of(&draw(&sample(), 100, 28));
  assert!(narrow.contains("0 lines/min"), "{narrow}");
  assert!(
    text.contains("cpu 3% · mem 212 MB · tokens not set up"),
    "{text}"
  );
  assert!(text.contains("t full telemetry"), "{text}");
  let y = text
    .lines()
    .position(|l| l.contains("▲ needs an answer"))
    .unwrap();
  let line = text.lines().nth(y).unwrap();
  let x = line
    .find('█')
    .map(|at| line[..at].chars().count())
    .expect("a full bar");
  assert_eq!(buf[(x as u16, y as u16)].fg, theme.title);
}

#[test]
fn the_telemetry_view_fits_any_size() {
  let mut many = telemetry_sample();
  for i in 0..40 {
    let mut row = many.rows[i % 5].clone();
    row.name = format!("extra-{i}");
    many.rows.push(row);
  }
  many.selected = Some(44);
  many.notice = Some("x".repeat(400));
  let mut empty_series = telemetry_sample();
  empty_series.detail.as_mut().unwrap().series = Series::default();
  for cols in [100, 101, 119, 120, 139, 160, 300] {
    for rows in [28, 29, 36, 45, 80] {
      let _ = draw_telemetry(&telemetry_sample(), cols, rows);
      let _ = draw_telemetry(&empty_series, cols, rows);
      let text = text_of(&draw_telemetry(&many, cols, rows));
      // The table scrolled to the selected row.
      assert!(text.contains("extra-39"), "{cols}x{rows}\n{text}");
    }
  }
  let text = text_of(&draw_telemetry(&telemetry_sample(), 99, 40));
  assert!(text.starts_with("kevin: pane too small (99x40)"));
}
