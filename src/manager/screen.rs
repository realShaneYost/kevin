//! An agent's Screen: the grid of what its terminal currently shows.
//!
//! The terminal parser sits behind this one type, so a different emulator
//! could replace it without touching the rest of the program.

use std::num::NonZeroU16;

/// Collects what the parser reports back: answers the agent is waiting for,
/// and sequences nobody handled.
#[derive(Default)]
struct Reports {
  replies: Vec<u8>,
  unhandled: Vec<String>,
}

impl vt100::Callbacks for Reports {
  fn unhandled_csi(
    &mut self,
    screen: &mut vt100::Screen,
    i1: Option<u8>,
    i2: Option<u8>,
    params: &[&[u16]],
    c: char,
  ) {
    let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
    match (i1, i2, c, first) {
      // Device status: "are you there?"
      (None, None, 'n', 5) => self.replies.extend_from_slice(b"\x1b[0n"),
      // Cursor position, the question full-screen programs ask most.
      (None, None, 'n', 6) => {
        let (row, col) = screen.cursor_position();
        self
          .replies
          .extend_from_slice(format!("\x1b[{};{}R", row + 1, col + 1).as_bytes());
      }
      (Some(b'?'), None, 'n', 6) => {
        let (row, col) = screen.cursor_position();
        self
          .replies
          .extend_from_slice(format!("\x1b[?{};{}R", row + 1, col + 1).as_bytes());
      }
      // Device attributes: "what are you?" A VT100 with the advanced video option.
      (None, None, 'c', 0) => self.replies.extend_from_slice(b"\x1b[?1;2c"),
      _ => {
        if self.unhandled.len() < 64 {
          self.unhandled.push(format!(
            "CSI {:?} {:?} {:?} {c:?}",
            i1.map(char::from),
            i2.map(char::from),
            params
          ));
        }
      }
    }
  }

  fn unhandled_escape(&mut self, _: &mut vt100::Screen, i1: Option<u8>, i2: Option<u8>, b: u8) {
    if self.unhandled.len() < 64 {
      self.unhandled.push(format!(
        "ESC {:?} {:?} {:?}",
        i1.map(char::from),
        i2.map(char::from),
        char::from(b)
      ));
    }
  }
}

fn nz(value: u16) -> NonZeroU16 {
  NonZeroU16::new(value.max(1)).unwrap_or(NonZeroU16::MIN)
}

pub struct Screen {
  parser: vt100::Parser<Reports>,
  /// The text at the last call to [`Screen::take_change`].
  last_text: String,
  /// Newlines seen in the byte stream since the start.
  pub newlines: u64,
  /// Bytes seen since the start.
  pub bytes: u64,
  /// The full-screen view as it was when the program last left the
  /// alternate screen. A full-screen program leaves it on exit, which
  /// restores a terminal that is usually empty.
  left_behind: Option<vt100::Screen>,
}

/// The sequences that leave the alternate screen.
const LEAVE_ALTERNATE: [&[u8]; 3] = [b"\x1b[?1049l", b"\x1b[?1047l", b"\x1b[?47l"];

/// Where the first leave-alternate-screen sequence starts, and its length.
fn find_leave(bytes: &[u8]) -> Option<(usize, usize)> {
  (0..bytes.len())
    .filter(|i| bytes[*i] == 0x1b)
    .find_map(|i| {
      let len = LEAVE_ALTERNATE
        .iter()
        .find(|seq| bytes[i..].starts_with(seq))?
        .len();
      Some((i, len))
    })
}

impl Screen {
  pub fn new(rows: u16, cols: u16, scrollback: usize) -> Screen {
    Screen {
      parser: vt100::Parser::new_with_callbacks(nz(rows), nz(cols), scrollback, Reports::default()),
      last_text: String::new(),
      newlines: 0,
      bytes: 0,
      left_behind: None,
    }
  }

  /// Feeds the agent's output in. Returns the bytes to type back to the agent
  /// when it asked the terminal a question.
  pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
    self.bytes += bytes.len() as u64;
    self.newlines += bytes.iter().filter(|&&b| b == b'\n').count() as u64;
    let mut rest = bytes;
    while let Some((at, len)) = find_leave(rest) {
      self.parser.process(&rest[..at]);
      if self.parser.screen().alternate_screen() {
        self.left_behind = Some(self.parser.screen().clone());
      }
      self.parser.process(&rest[at..at + len]);
      rest = &rest[at + len..];
    }
    self.parser.process(rest);
    let reports = self.parser.callbacks_mut();
    for seq in reports.unhandled.drain(..) {
      log::debug!("unhandled terminal sequence: {seq}");
    }
    std::mem::take(&mut reports.replies)
  }

  pub fn resize(&mut self, rows: u16, cols: u16) {
    self.parser.set_size(nz(rows), nz(cols));
  }

  /// (rows, cols)
  pub fn size(&self) -> (u16, u16) {
    let (rows, cols) = self.parser.screen().size();
    (rows.get(), cols.get())
  }

  /// The parser's own view, for painting cell by cell.
  pub fn vt(&self) -> &vt100::Screen {
    self.parser.screen()
  }

  /// The visible text, one string per row, without trailing spaces.
  pub fn lines(&self) -> Vec<String> {
    let (_, cols) = self.size();
    self
      .parser
      .screen()
      .rows(0, cols)
      .map(|row| row.trim_end().to_string())
      .collect()
  }

  /// What to show once the program has ended: its last full-screen view,
  /// followed by anything it printed after leaving it. For a program that
  /// never used the alternate screen this is the same as [`Screen::lines`].
  pub fn final_lines(&self) -> Vec<String> {
    let now = self.parser.screen();
    let Some(old) = self
      .left_behind
      .as_ref()
      .filter(|_| !now.alternate_screen())
    else {
      return self.lines();
    };
    let cols = old.size().1.get();
    let mut lines: Vec<String> = old
      .rows(0, cols)
      .map(|row| row.trim_end().to_string())
      .collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
      lines.pop();
    }
    let after: Vec<String> = self
      .lines()
      .into_iter()
      .filter(|l| !l.trim().is_empty())
      .collect();
    if !after.is_empty() {
      lines.push(String::new());
      lines.extend(after);
    }
    lines
  }

  /// The whole visible text.
  pub fn text(&self) -> String {
    self.lines().join("\n")
  }

  /// The last `count` rows that are not empty, top to bottom.
  pub fn tail(&self, count: usize) -> Vec<String> {
    let mut rows: Vec<String> = self
      .lines()
      .into_iter()
      .rev()
      .filter(|row| !row.trim().is_empty())
      .take(count)
      .collect();
    rows.reverse();
    rows
  }

  /// True when the visible text differs from the last time this was called.
  /// Colours and the cursor do not count, so a blinking cursor is not activity.
  pub fn take_change(&mut self) -> bool {
    let now = self.text();
    if now == self.last_text {
      return false;
    }
    self.last_text = now;
    true
  }

  pub fn bracketed_paste(&self) -> bool {
    self.parser.screen().bracketed_paste()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_last_full_screen_view_is_kept() {
    let mut screen = Screen::new(6, 40, 0);
    screen.feed(b"shell prompt\r\n");
    assert_eq!(
      screen.final_lines(),
      screen.lines(),
      "nothing left behind yet"
    );
    // Enter the alternate screen, draw, then leave and say goodbye in one write.
    screen.feed(b"\x1b[?1049h\x1b[H\x1b[2Jthe question\r\nsecond line");
    assert_eq!(
      screen.final_lines(),
      screen.lines(),
      "still on the alternate screen"
    );
    screen.feed(b"\r\nlast words\x1b[?1049lgoodbye\r\n");
    assert!(
      !screen.text().contains("the question"),
      "the terminal itself is restored"
    );
    let kept = screen.final_lines();
    assert_eq!(kept[..3], ["the question", "second line", "last words"]);
    assert_eq!(kept[3], "");
    assert!(kept[4..].iter().any(|l| l.contains("goodbye")), "{kept:?}");
    assert!(
      kept[4..].iter().any(|l| l.contains("shell prompt")),
      "{kept:?}"
    );
    // Back on the alternate screen, the live view counts again.
    screen.feed(b"\x1b[?1049hnew view");
    assert_eq!(screen.final_lines(), screen.lines());
  }

  #[test]
  fn text_and_tail() {
    let mut s = Screen::new(6, 20, 0);
    assert!(s.feed(b"one\r\n\r\ntwo\r\n\x1b[31mthree\x1b[0m").is_empty());
    assert_eq!(s.lines()[0], "one");
    assert_eq!(s.tail(2), vec!["two".to_string(), "three".to_string()]);
    assert_eq!(s.newlines, 3);
    assert_eq!(s.size(), (6, 20));
  }

  #[test]
  fn colour_and_cursor_are_not_a_change() {
    let mut s = Screen::new(4, 20, 0);
    s.feed(b"hello");
    assert!(s.take_change());
    assert!(!s.take_change());
    // Same text again in another colour, then move the cursor.
    s.feed(b"\r\x1b[32mhello\x1b[0m\x1b[3;3H");
    assert!(!s.take_change());
    s.feed(b"\x1b[1;1Hjello");
    assert!(s.take_change());
  }

  #[test]
  fn answers_terminal_questions() {
    let mut s = Screen::new(10, 40, 0);
    assert_eq!(s.feed(b"\x1b[5n"), b"\x1b[0n");
    assert_eq!(s.feed(b"\x1b[4;7H\x1b[6n"), b"\x1b[4;7R");
    assert_eq!(s.feed(b"\x1b[c"), b"\x1b[?1;2c");
    // An unknown question gets no answer.
    assert!(s.feed(b"\x1b[>c").is_empty());
  }

  #[test]
  fn full_screen_sequences() {
    let mut s = Screen::new(5, 30, 0);
    // Alternate screen, a scroll region of rows 2 to 4, three lines pushed through it.
    s.feed(b"\x1b[?1049h\x1b[2J\x1b[1;1Hstatus\x1b[2;4r");
    for line in ["a", "b", "c", "d"] {
      s.feed(format!("\x1b[4;1H\r\n{line}").as_bytes());
    }
    assert_eq!(s.lines(), vec!["status", "b", "c", "d", ""]);
    assert!(s.vt().alternate_screen());
    s.feed(b"\x1b[?2004h");
    assert!(s.bracketed_paste());
    s.resize(8, 40);
    assert_eq!(s.size(), (8, 40));
  }
}
