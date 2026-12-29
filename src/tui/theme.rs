//! The Nord colours (spec section 13.5).

use ratatui_core::style::{Color, Modifier, Style};

use crate::config::Truecolor;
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
  /// The theme for the terminal kevin runs in: 24-bit colour where the
  /// terminal takes it, else the nearest of the 256 standard colours.
  pub fn for_terminal(setting: Truecolor) -> Theme {
    Theme::nord(truecolor(setting, |name| std::env::var(name).ok()).0)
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

/// Terminals known to take 24-bit colour, by what they put in `TERM_PROGRAM`.
const PROGRAMS: [&str; 7] = [
  "iTerm.app",
  "WezTerm",
  "vscode",
  "ghostty",
  "Hyper",
  "Tabby",
  "rio",
];

/// The same, by the start of `TERM`.
const TERMS: [&str; 7] = [
  "xterm-kitty",
  "xterm-ghostty",
  "alacritty",
  "wezterm",
  "foot",
  "contour",
  "rio",
];

/// Whether to send 24-bit colours, and the reason in a few words. `var`
/// reads an environment variable.
///
/// The 256 standard colours have no blue-grey, so without 24-bit colour the
/// Nord background comes out as a plain grey. Few terminals set `COLORTERM`
/// inside WSL, so that variable alone is not enough to go by.
pub fn truecolor(setting: Truecolor, var: impl Fn(&str) -> Option<String>) -> (bool, String) {
  let get = |name: &str| var(name).filter(|value| !value.trim().is_empty());
  match setting {
    Truecolor::Always => return (true, "ui.truecolor is \"always\"".to_string()),
    Truecolor::Never => return (false, "ui.truecolor is \"never\"".to_string()),
    Truecolor::Auto => {}
  }
  if let Some(value) = get("COLORTERM")
    && (value == "truecolor" || value == "24bit")
  {
    return (true, format!("COLORTERM is {value}"));
  }
  if get("WT_SESSION").is_some() {
    return (true, "the terminal is Windows Terminal".to_string());
  }
  if get("WSL_DISTRO_NAME").is_some() {
    // Windows Terminal, the Windows console, VS Code and mintty all take it.
    return (
      true,
      "this is WSL, and Windows terminals take it".to_string(),
    );
  }
  if let Some(program) = get("TERM_PROGRAM")
    && PROGRAMS.contains(&program.as_str())
  {
    return (true, format!("the terminal is {program}"));
  }
  if let Some(term) = get("TERM")
    && (term.contains("direct")
      || term.contains("truecolor")
      || TERMS.iter().any(|known| term.starts_with(known)))
  {
    return (true, format!("TERM is {term}"));
  }
  if get("TMUX").is_some() {
    // tmux turns 24-bit colours into the nearest of 256 by itself when the
    // terminal around it cannot show them.
    return (
      true,
      "this is tmux, which converts where it has to".to_string(),
    );
  }
  (
    false,
    "the terminal does not say that it takes 24-bit colour".to_string(),
  )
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
  fn the_nord_background_needs_24_bit_colour() {
    // What a terminal without it shows: plain greys, with no blue in them.
    assert_eq!(nearest_256(0x2E, 0x34, 0x40), 236);
    assert_eq!(nearest_256(0x43, 0x4C, 0x5E), 239);
  }

  #[test]
  fn decides_on_24_bit_colour_from_the_terminal() {
    let with = |pairs: &'static [(&'static str, &'static str)]| {
      move |name: &str| {
        pairs
          .iter()
          .find(|(key, _)| *key == name)
          .map(|(_, value)| value.to_string())
      }
    };
    let auto = |pairs| truecolor(Truecolor::Auto, with(pairs)).0;
    // A bare terminal says nothing, and gets the 256 colours.
    assert!(!auto(&[]));
    assert!(!auto(&[("TERM", "xterm-256color")]));
    assert!(!auto(&[
      ("COLORTERM", "yes"),
      ("TERM_PROGRAM", "Apple_Terminal")
    ]));
    // An empty variable counts as not set.
    assert!(!auto(&[("WT_SESSION", ""), ("COLORTERM", " ")]));
    assert!(auto(&[("COLORTERM", "truecolor")]));
    assert!(auto(&[("COLORTERM", "24bit")]));
    // WSL: these terminals take 24-bit colour and do not set COLORTERM.
    assert!(auto(&[("TERM", "xterm-256color"), ("WT_SESSION", "0a1b")]));
    assert!(auto(&[
      ("TERM", "xterm-256color"),
      ("WSL_DISTRO_NAME", "Ubuntu")
    ]));
    assert!(auto(&[("TERM_PROGRAM", "vscode")]));
    assert!(auto(&[("TERM", "xterm-kitty")]));
    assert!(auto(&[("TERM", "xterm-direct")]));
    assert!(auto(&[
      ("TERM", "tmux-256color"),
      ("TMUX", "/tmp/tmux-1000/default,1,0")
    ]));
    // The setting wins over everything the terminal says.
    assert!(truecolor(Truecolor::Always, with(&[])).0);
    assert!(!truecolor(Truecolor::Never, with(&[("COLORTERM", "truecolor")])).0);
    let (_, why) = truecolor(Truecolor::Auto, with(&[("WT_SESSION", "0a1b")]));
    assert_eq!(why, "the terminal is Windows Terminal");
  }

  #[test]
  fn each_kind_of_state_has_a_colour() {
    let t = Theme::nord(true);
    assert_eq!(t.state(State::NeedsInput), t.warn);
    assert_eq!(t.state(State::Closed), t.good);
    assert_eq!(t.state(State::Failed), t.bad);
  }
}
