//! The Nord colours (spec section 13.5).

use ratatui_core::style::{Color, Modifier, Style};

use crate::manager::status::State;

#[derive(Debug, Clone, Copy)]
pub struct Theme {
  pub bg: Color,
  pub bar: Color,
  pub selected: Color,
  pub border: Color,
  pub text: Color,
  pub bright: Color,
  /// Working, keys.
  pub accent: Color,
  /// Panel titles, output bars.
  pub title: Color,
  /// Failed, exited.
  pub bad: Color,
  /// Needs input.
  pub warn: Color,
  /// Done, memory.
  pub good: Color,
  pub tokens: Color,
  /// Labels. nord3 is too dark for text on nord0.
  pub dim: Color,
  /// False when the terminal only takes the 256 standard colours.
  pub truecolor: bool,
}

impl Theme {
  /// 24-bit colour when the terminal says it can, else the nearest of the
  /// 256 standard colours.
  pub fn from_env() -> Theme {
    let truecolor = std::env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit");
    Theme::nord(truecolor)
  }

  pub fn nord(truecolor: bool) -> Theme {
    let c = |hex: u32| {
      let (r, g, b) = ((hex >> 16) as u8, (hex >> 8) as u8, hex as u8);
      if truecolor {
        Color::Rgb(r, g, b)
      } else {
        Color::Indexed(nearest_256(r, g, b))
      }
    };
    Theme {
      bg: c(0x2E3440),
      bar: c(0x3B4252),
      selected: c(0x434C5E),
      border: c(0x4C566A),
      text: c(0xD8DEE9),
      bright: c(0xECEFF4),
      accent: c(0x88C0D0),
      title: c(0x81A1C1),
      bad: c(0xBF616A),
      warn: c(0xEBCB8B),
      good: c(0xA3BE8C),
      tokens: c(0xB48EAD),
      dim: c(0xA7B1C2),
      truecolor,
    }
  }

  /// A colour an agent asked for by its red, green and blue values.
  pub fn rgb(&self, r: u8, g: u8, b: u8) -> Color {
    if self.truecolor {
      Color::Rgb(r, g, b)
    } else {
      Color::Indexed(nearest_256(r, g, b))
    }
  }

  pub fn base(&self) -> Style {
    Style::new().fg(self.text).bg(self.bg)
  }

  pub fn fg(&self, color: Color) -> Style {
    Style::new().fg(color)
  }

  pub fn bold(&self, color: Color) -> Style {
    Style::new().fg(color).add_modifier(Modifier::BOLD)
  }

  pub fn state(&self, state: State) -> Color {
    match state {
      State::Starting | State::Quiet => self.dim,
      State::Working => self.accent,
      State::NeedsInput => self.warn,
      State::Done | State::Closed => self.good,
      State::Exited | State::Failed => self.bad,
    }
  }
}

/// The closest entry of the 256-colour table: the 6x6x6 cube or the grey ramp.
fn nearest_256(r: u8, g: u8, b: u8) -> u8 {
  const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
  let step = |v: u8| {
    (0..6)
      .min_by_key(|i| (STEPS[*i] as i32 - v as i32).abs())
      .unwrap_or(0)
  };
  let distance = |c: (u8, u8, u8)| {
    let d = |a: u8, b: u8| (a as i32 - b as i32).pow(2);
    d(c.0, r) + d(c.1, g) + d(c.2, b)
  };
  let (ri, gi, bi) = (step(r), step(g), step(b));
  let cube = (STEPS[ri], STEPS[gi], STEPS[bi]);
  let grey_index = ((r as u32 + g as u32 + b as u32) / 3)
    .saturating_sub(8)
    .min(230)
    / 10;
  let grey_value = (8 + grey_index * 10) as u8;
  if distance((grey_value, grey_value, grey_value)) < distance(cube) {
    232 + grey_index as u8
  } else {
    (16 + 36 * ri + 6 * gi + bi) as u8
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn falls_back_to_256_colours() {
    assert_eq!(nearest_256(0, 0, 0), 16);
    assert_eq!(nearest_256(255, 255, 255), 231);
    assert_eq!(nearest_256(128, 128, 128), 244);
    assert_eq!(nearest_256(255, 0, 0), 196);
    assert!(matches!(Theme::nord(true).bg, Color::Rgb(0x2E, 0x34, 0x40)));
    assert!(matches!(Theme::nord(false).bg, Color::Indexed(_)));
  }

  #[test]
  fn each_kind_of_state_has_a_colour() {
    let t = Theme::nord(true);
    assert_eq!(t.state(State::NeedsInput), t.warn);
    assert_eq!(t.state(State::Closed), t.good);
    assert_eq!(t.state(State::Failed), t.bad);
  }
}
