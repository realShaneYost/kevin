//! Snapshots of the dashboard, drawn from fixed sample data (the data of
//! docs/mockups/dashboard.svg) and compared with the text files in
//! tests/golden/.
//!
//! After a deliberate change to the layout, rewrite them with
//!   KEVIN_UPDATE_GOLDEN=1 cargo test --test render
//! and read the diff before committing it.

use std::path::PathBuf;

use kevin::manager::findings::Item;
use kevin::manager::screen::Screen;
use kevin::manager::status::State;
use kevin::tui::attached::{self, Chip};
use kevin::tui::dashboard::{self, Detail, Modal, Row, View};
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
    // Display order: the agent that needs input first, the rest in spawn order.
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
      screen: screen.iter().map(|l| (l.to_string(), l.starts_with('?'))).collect(),
    }),
    shim_up_secs: Some(6 * 3600 + 42 * 60),
    shim_calls: 14,
    socket: "~/.kevin/kevin.sock".to_string(),
    notice: None,
    closing: false,
    modal: None,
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
