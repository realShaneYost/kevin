//! Snapshots of the dashboard, drawn from fixed sample data (the data of
//! docs/mockups/dashboard.svg) and compared with the text files in
//! tests/golden/.
//!
//! After a deliberate change to the layout, rewrite them with
//!   KEVIN_UPDATE_GOLDEN=1 cargo test --test render
//! and read the diff before committing it.

use std::path::PathBuf;

use kevin::manager::findings::Item;
use kevin::manager::status::State;
use kevin::tui::dashboard::{self, Detail, Modal, Row, View};
use kevin::tui::theme::Theme;
use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::Color;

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
    for x in 0..area.width {
      line.push_str(buf[(x, y)].symbol());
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
