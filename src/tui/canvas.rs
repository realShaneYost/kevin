//! A drawing surface shared by the three views: the buffer, the theme, and
//! writes that cannot leave the buffer.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};
use ratatui_core::text::Line;
use ratatui_core::widgets::Widget;
use ratatui_widgets::block::Block;
use ratatui_widgets::borders::BorderType;

use crate::tui::text::{fit, width};
use crate::tui::theme::Theme;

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
