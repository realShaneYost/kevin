//! The attached view: one agent's own terminal UI between two one-line bars
//! (spec section 13.2). Kevin draws nothing inside the agent's area. It
//! paints the agent's screen cell for cell.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Color, Modifier, Style};

use crate::manager::status::State;
use crate::paths::clock_span;
use crate::tui::canvas::Canvas;
use crate::tui::text::{clean, fit, width};
use crate::tui::theme::Theme;

/// One agent on the bottom strip.
#[derive(Debug, Clone)]
pub struct Chip {
  pub number: usize,
  pub name: String,
  pub state: State,
  /// The agent this view is attached to.
  pub current: bool,
}

pub struct View<'a> {
  /// The detach key as the user wrote it in the config, such as `ctrl-]`.
  pub detach_key: String,
  pub name: String,
  pub state: State,
  /// False once the agent's process has ended. The view is then read only.
  pub alive: bool,
  /// A remark shown with the state, such as "exit code 3".
  pub note: Option<String>,
  pub running_secs: u64,
  /// Every agent in number order.
  pub chips: Vec<Chip>,
  pub screen: &'a vt100::Screen,
  /// What the agent printed after it left its full-screen view. Only an
  /// agent that has ended has any.
  pub after: Vec<String>,
}

/// The part of a pane the agent's screen is painted in.
pub fn screen_area(area: Rect) -> Rect {
  Rect::new(
    area.x,
    area.y + 1,
    area.width,
    area.height.saturating_sub(2),
  )
}

/// Paints the whole view. Returns where the terminal's cursor belongs, when
/// the agent shows one.
pub fn render(view: &View<'_>, theme: &Theme, buf: &mut Buffer) -> Option<(u16, u16)> {
  let area = *buf.area();
  let mut c = Canvas { buf, theme };
  if c.too_small() {
    return None;
  }
  top_bar(&mut c, view, Rect::new(area.x, area.y, area.width, 1));
  let inside = screen_area(area);
  paint_screen(view.screen, theme, inside, c.buf);
  printed_after(&mut c, &view.after, inside);
  strip(
    &mut c,
    view,
    Rect::new(area.x, area.bottom() - 1, area.width, 1),
  );

  if !view.alive || view.screen.hide_cursor() {
    return None;
  }
  let (row, col) = view.screen.cursor_position();
  (row < inside.height && col < inside.width).then_some((inside.x + col, inside.y + row))
}

/// Paints a terminal screen into an area, cell for cell. A screen larger
/// than the area is cut at the right and the bottom.
///
/// The agent's default colours become the theme's text and background, so
/// its area matches the bars around it. Its other colours pass through.
// TODO(v2): scroll mode would paint from the parser's scrollback here. The
// offset is fixed at 0, which is the live screen.
pub fn paint_screen(screen: &vt100::Screen, theme: &Theme, area: Rect, buf: &mut Buffer) {
  let area = area.intersection(*buf.area());
  let (rows, cols) = screen.size();
  let (rows, cols) = (rows.get().min(area.height), cols.get().min(area.width));
  let colour = |c: vt100::Color, default: Color| match c {
    vt100::Color::Default => default,
    vt100::Color::Idx(i) => Color::Indexed(i),
    vt100::Color::Rgb(r, g, b) => theme.rgb(r, g, b),
  };
  for row in 0..rows {
    for col in 0..cols {
      let Some(cell) = screen.cell(row, col) else {
        continue;
      };
      let Some(out) = buf.cell_mut((area.x + col, area.y + row)) else {
        continue;
      };
      let mut style = Style::new()
        .fg(colour(cell.fgcolor(), theme.text))
        .bg(colour(cell.bgcolor(), theme.bg));
      for (on, modifier) in [
        (cell.bold(), Modifier::BOLD),
        (cell.dim(), Modifier::DIM),
        (cell.italic(), Modifier::ITALIC),
        (cell.underline(), Modifier::UNDERLINED),
        (cell.inverse(), Modifier::REVERSED),
      ] {
        if on {
          style = style.add_modifier(modifier);
        }
      }
      out.reset();
      out.set_style(style);
      // The second half of a wide character stays blank: the terminal draws
      // the first half over both cells. A wide character cut in half by the
      // edge of the area is left out.
      let cut_in_half = cell.is_wide() && col + 1 >= cols;
      if cell.has_contents() && !cell.is_wide_continuation() && !cut_in_half {
        out.set_symbol(cell.contents());
      }
    }
  }
}

/// What an ended agent printed after leaving its full-screen view, such as
/// an error on its way out. It goes over the bottom rows, under a rule that
/// says what it is.
fn printed_after(c: &mut Canvas<'_>, after: &[String], area: Rect) {
  if after.is_empty() || area.height < 4 {
    return;
  }
  let theme = c.theme;
  let room = (area.height / 2) as usize - 1;
  let lines = &after[after.len().saturating_sub(room)..];
  let top = area.bottom() - lines.len() as u16 - 1;
  c.fill(
    Rect::new(area.x, top, area.width, lines.len() as u16 + 1),
    theme.bg,
  );
  let label = "── printed after it left its full-screen view ";
  let rule = format!(
    "{label}{}",
    "─".repeat((area.width as usize).saturating_sub(width(label)))
  );
  c.buf.set_stringn(
    area.x,
    top,
    &rule,
    area.width as usize,
    Style::new().fg(theme.border),
  );
  for (i, line) in lines.iter().enumerate() {
    c.buf.set_stringn(
      area.x,
      top + 1 + i as u16,
      clean(line),
      area.width as usize,
      c.text(),
    );
  }
}

fn key_style(theme: &Theme) -> Style {
  Style::new().fg(theme.accent).add_modifier(Modifier::BOLD)
}

fn top_bar(c: &mut Canvas<'_>, view: &View<'_>, area: Rect) {
  let theme = c.theme;
  c.fill(area, theme.bar);
  let y = area.y;

  // Right first, so the left part knows where to stop.
  let total = view.chips.len();
  let position = view
    .chips
    .iter()
    .position(|chip| chip.current)
    .map_or(0, |i| i + 1);
  let right = c.put_right(
    area.right() - 1,
    y,
    &format!("agent {position} of {total}"),
    c.dim(),
  );
  let limit = right.saturating_sub(2);
  let room = |at: u16| limit.saturating_sub(at);

  let mut at = area.x + 1;
  at += c.put(at, y, &view.detach_key, room(at), key_style(theme)) + 1;
  at += c.put(at, y, "dashboard", room(at), c.text()) + 2;
  at += c.put(at, y, "│", room(at), Style::new().fg(theme.border)) + 2;
  at += c.put(at, y, &view.name, room(at).min(32), c.bright()) + 2;

  let colour = Style::new().fg(theme.state(view.state));
  at += c.put(at, y, view.state.glyph(), room(at), colour) + 1;
  at += c.put(at, y, view.state.word(), room(at), colour);
  if let Some(note) = &view.note {
    at += c.put(at, y, &format!(" · {}", clean(note)), room(at), c.dim());
  }
  at += 2;
  at += c.put(at, y, &clock_span(view.running_secs), room(at), c.text()) + 2;
  if !view.alive {
    c.put(at, y, "finished, read only", room(at), c.dim());
  }
}

/// How much of each agent's name the bottom strip shows.
#[derive(Clone, Copy)]
enum Names {
  Full,
  Short(usize),
  None,
}

fn chip_label(chip: &Chip, names: Names) -> String {
  match names {
    Names::Full => format!("{} {}", chip.number, chip.name),
    Names::Short(max) => format!("{} {}", chip.number, fit(&chip.name, max)),
    Names::None => chip.number.to_string(),
  }
}

/// The width of all chips: a space each side of "label glyph", and one
/// space between chips.
fn chips_width(chips: &[Chip], names: Names) -> usize {
  let each: usize = chips
    .iter()
    .map(|chip| width(&chip_label(chip, names)) + 4)
    .sum();
  each + chips.len().saturating_sub(1)
}

fn strip(c: &mut Canvas<'_>, view: &View<'_>, area: Rect) {
  let theme = c.theme;
  c.fill(area, theme.bar);
  let y = area.y;

  // The hint on the right: how to get to another agent.
  let numbers = view.chips.iter().map(|chip| chip.number.min(9));
  let (low, high) = (numbers.clone().min(), numbers.max());
  let mut limit = area.right() - 1;
  if let (Some(low), Some(high)) = (low, high)
    && low != high
  {
    let mut right = c.put_right(limit, y, " to jump", c.text());
    right = c.put_right(right, y, &format!("{low}-{high}"), key_style(theme));
    right = c.put_right(right, y, " then ", c.text());
    limit = c.put_right(right, y, &view.detach_key, key_style(theme));
  } else {
    let right = c.put_right(limit, y, " dashboard", c.text());
    limit = c.put_right(right, y, &view.detach_key, key_style(theme));
  }
  if !view.alive {
    limit = c.put_right(limit, y, "read only · ", c.dim());
  }
  let limit = limit.saturating_sub(2);

  // The chips, with as much of the names as there is room for.
  let room = limit.saturating_sub(area.x + 1) as usize;
  let names = [Names::Full, Names::Short(12), Names::Short(6), Names::None]
    .into_iter()
    .find(|names| chips_width(&view.chips, *names) <= room)
    .unwrap_or(Names::None);
  let mut at = area.x + 1;
  for chip in &view.chips {
    let label = chip_label(chip, names);
    let chip_width = width(&label) as u16 + 4;
    if at + chip_width > limit {
      // More agents than fit even as bare numbers.
      c.put(at, y, "…", 1, c.dim());
      break;
    }
    let (bg, text) = if chip.current {
      (theme.selected, c.bright())
    } else {
      (theme.bar, c.text())
    };
    c.fill(Rect::new(at, y, chip_width, 1), bg);
    let used = c.put(at + 1, y, &label, chip_width, text.bg(bg));
    c.put(
      at + 2 + used,
      y,
      chip.state.glyph(),
      1,
      Style::new().fg(theme.state(chip.state)).bg(bg),
    );
    at += chip_width + 1;
  }
}
