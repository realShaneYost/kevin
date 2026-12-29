//! A drawing surface shared by the three views: the buffer, the theme, and
//! writes that cannot leave the buffer.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::text::Line;
use ratatui_core::widgets::Widget;
use ratatui_widgets::block::Block;
use ratatui_widgets::borders::BorderType;

use crate::manager::status::State;
use crate::tui::text::{fit, width};
use crate::tui::theme::Theme;

/// A bar's height in eighths of a cell.
const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// The smallest pane the views are laid out for (spec section 13.6).
pub const MIN_COLS: u16 = 100;
pub const MIN_ROWS: u16 = 28;

/// True when a pane of this size gets the "pane too small" line.
pub fn too_small(cols: u16, rows: u16) -> bool {
  cols < MIN_COLS || rows < MIN_ROWS
}

/// A buffer with the theme, and writes that cannot leave the buffer.
pub struct Canvas<'a> {
  pub buf: &'a mut Buffer,
  pub theme: &'a Theme,
}

impl Canvas<'_> {
  /// Clears the buffer to the background. When the pane is too small for a
  /// layout it writes the one line that says so and returns true.
  pub fn too_small(&mut self) -> bool {
    let area = *self.buf.area();
    self.fill(area, self.theme.bg);
    if !too_small(area.width, area.height) {
      return false;
    }
    let text = format!(
      "kevin: pane too small ({}x{}). It needs {MIN_COLS}x{MIN_ROWS}.",
      area.width, area.height
    );
    // Cut without an ellipsis, so even a few cells say what this is.
    self.buf.set_stringn(
      area.x,
      area.y,
      &text,
      area.width as usize,
      Style::new().fg(self.theme.warn),
    );
    true
  }

  /// Writes text at a position, cut to `max` cells. Returns the cells used.
  pub fn put(&mut self, x: u16, y: u16, text: &str, max: u16, style: Style) -> u16 {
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
  pub fn put_right(&mut self, right: u16, y: u16, text: &str, style: Style) -> u16 {
    let w = width(text) as u16;
    let x = right.saturating_sub(w);
    self.put(x, y, text, w, style);
    x
  }

  pub fn fill(&mut self, area: Rect, color: Color) {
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
  pub fn panel(&mut self, area: Rect, title: &str) -> Rect {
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

  /// Draws values as bars that grow from the bottom of the area, one cell
  /// wide each, with the newest at the right edge. `top` is the value a bar
  /// of full height stands for. A zero is a thin line in the border colour,
  /// so the time that is covered stays visible. A `NAN` is time without a
  /// value and stays empty.
  pub fn bars(&mut self, area: Rect, values: &[f64], top: f64, color: Color) {
    let area = area.intersection(*self.buf.area());
    if area.is_empty() {
      return;
    }
    let values = &values[values.len().saturating_sub(area.width as usize)..];
    let left = area.right() - values.len() as u16;
    let steps = area.height as usize * 8;
    let top = if top > 0.0 { top } else { 1.0 };
    for (i, value) in values.iter().enumerate() {
      let x = left + i as u16;
      if value.is_nan() {
        continue;
      }
      if *value <= 0.0 {
        let rule = Style::new().fg(self.theme.border);
        self.buf.set_stringn(x, area.bottom() - 1, "▁", 1, rule);
        continue;
      }
      // Anything above zero shows at least one eighth.
      let level = ((value / top) * steps as f64)
        .round()
        .clamp(1.0, steps as f64) as usize;
      for row in 0..area.height as usize {
        let filled = level.saturating_sub(row * 8).min(8);
        if filled == 0 {
          break;
        }
        let y = area.bottom() - 1 - row as u16;
        self
          .buf
          .set_stringn(x, y, EIGHTHS[filled], 1, Style::new().fg(color));
      }
    }
  }

  /// Writes how many agents are in each kind of state, ending at `right`.
  /// `closed` counts as done and `failed` with `exited`. When the counts
  /// would start before `left` they are left out as a whole: half a list
  /// of counts would be wrong.
  pub fn state_counts(&mut self, states: &[State], left: u16, right: u16, y: u16) {
    let theme = self.theme;
    if states.is_empty() {
      if left + 9 <= right {
        self.put_right(right, y, "no agents", self.dim());
      }
      return;
    }
    let groups: [(&[State], State); 6] = [
      (&[State::Starting], State::Starting),
      (&[State::Working], State::Working),
      (&[State::Quiet], State::Quiet),
      (&[State::NeedsInput], State::NeedsInput),
      (&[State::Done, State::Closed], State::Done),
      (&[State::Exited, State::Failed], State::Exited),
    ];
    let counted: Vec<(State, String)> = groups
      .iter()
      .map(|(members, shown)| {
        let n = states.iter().filter(|s| members.contains(s)).count();
        (*shown, n)
      })
      .filter(|(_, n)| *n > 0)
      .map(|(shown, n)| (shown, format!(" {n} {}", shown.word())))
      .collect();
    // A glyph, the text, and three cells between groups.
    let total: usize = counted
      .iter()
      .map(|(_, text)| 1 + width(text))
      .sum::<usize>()
      + 3 * counted.len().saturating_sub(1);
    if left as usize + total > right as usize {
      return;
    }
    let mut right = right;
    for (shown, text) in counted.iter().rev() {
      right = self.put_right(right, y, text, self.text());
      right = self.put_right(
        right,
        y,
        shown.glyph(),
        Style::new().fg(theme.state(*shown)),
      );
      right = right.saturating_sub(3);
    }
  }

  /// The style of a key in a hint: the accent colour, bold.
  pub fn key(&self) -> Style {
    Style::new()
      .fg(self.theme.accent)
      .add_modifier(Modifier::BOLD)
  }

  pub fn dim(&self) -> Style {
    Style::new().fg(self.theme.dim)
  }

  pub fn text(&self) -> Style {
    Style::new().fg(self.theme.text)
  }

  pub fn bright(&self) -> Style {
    Style::new()
      .fg(self.theme.bright)
      .add_modifier(Modifier::BOLD)
  }
}
