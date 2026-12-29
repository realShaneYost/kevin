//! Turns what the user typed back into the bytes a terminal would send, so
//! it can be passed on to the attached agent.
//!
//! crossterm has already decoded the bytes into key events. This is the
//! reverse, in the xterm form that terminal programs expect. Keys that only
//! exist in the newer keyboard protocols arrive here in their older form:
//! shift-enter, for one, is a plain Enter.
//!
// TODO(v2): mirror the agent's keyboard mode onto the outer terminal, if the
// real agent CLI turns out to need keys this cannot carry.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The bytes for one key. Empty for keys that have no byte form.
pub fn key(key: &KeyEvent, application_cursor: bool) -> Vec<u8> {
  let mods = key.modifiers;
  let ctrl = mods.contains(KeyModifiers::CONTROL);
  let alt = mods.contains(KeyModifiers::ALT);
  let shift = mods.contains(KeyModifiers::SHIFT);
  // The xterm modifier number: 1 plus shift 1, alt 2, ctrl 4.
  let number = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);

  // Keys that are a letter after "ESC [" (or "ESC O"), and keys that are a
  // number followed by "~".
  let letter = |final_byte: u8, ss3: bool| -> Vec<u8> {
    if number > 1 {
      format!("\x1b[1;{number}{}", final_byte as char).into_bytes()
    } else if ss3 {
      vec![0x1b, b'O', final_byte]
    } else {
      vec![0x1b, b'[', final_byte]
    }
  };
  let tilde = |code: u8| -> Vec<u8> {
    if number > 1 {
      format!("\x1b[{code};{number}~").into_bytes()
    } else {
      format!("\x1b[{code}~").into_bytes()
    }
  };
  // Keys that are one byte, with ESC in front when alt is held.
  let plain = |bytes: &[u8]| -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 1);
    if alt {
      out.push(0x1b);
    }
    out.extend_from_slice(bytes);
    out
  };

  match key.code {
    KeyCode::Char(c) => {
      if ctrl && let Some(byte) = control_byte(c) {
        return plain(&[byte]);
      }
      let mut utf8 = [0u8; 4];
      plain(c.encode_utf8(&mut utf8).as_bytes())
    }
    KeyCode::Enter => plain(b"\r"),
    KeyCode::Tab if shift => b"\x1b[Z".to_vec(),
    KeyCode::Tab => plain(b"\t"),
    KeyCode::BackTab => b"\x1b[Z".to_vec(),
    KeyCode::Backspace if ctrl => plain(&[0x08]),
    KeyCode::Backspace => plain(&[0x7f]),
    KeyCode::Esc => plain(&[0x1b]),
    KeyCode::Up => letter(b'A', application_cursor),
    KeyCode::Down => letter(b'B', application_cursor),
    KeyCode::Right => letter(b'C', application_cursor),
    KeyCode::Left => letter(b'D', application_cursor),
    KeyCode::Home => letter(b'H', application_cursor),
    KeyCode::End => letter(b'F', application_cursor),
    KeyCode::Insert => tilde(2),
    KeyCode::Delete => tilde(3),
    KeyCode::PageUp => tilde(5),
    KeyCode::PageDown => tilde(6),
    KeyCode::F(n @ 1..=4) => letter(b'P' + n - 1, true),
    KeyCode::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][n as usize - 5]),
    _ => Vec::new(),
  }
}

/// The byte a terminal sends for ctrl with this character.
///
/// crossterm reports the bytes 0x1C to 0x1F as ctrl with `4` to `7`, and 0x00
/// as ctrl-space, so those are taken back the same way.
fn control_byte(c: char) -> Option<u8> {
  Some(match c {
    'a'..='z' => c as u8 - b'a' + 1,
    'A'..='Z' => c as u8 - b'A' + 1,
    ' ' | '@' | '2' => 0x00,
    '[' | '3' => 0x1b,
    '\\' | '4' => 0x1c,
    ']' | '5' => 0x1d,
    '^' | '6' => 0x1e,
    '_' | '7' => 0x1f,
    '?' | '8' => 0x7f,
    _ => return None,
  })
}

/// Pasted text, wrapped in the bracketed-paste markers when the agent has
/// asked for them. Without them a paste is typed: each line end becomes the
/// Enter key, as a terminal would send it.
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
  if bracketed {
    // The end marker inside the text would end the paste early.
    let safe = text.replace("\x1b[201~", "");
    let mut out = b"\x1b[200~".to_vec();
    out.extend_from_slice(safe.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
  } else {
    text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
  }
}

/// The byte for a `ui.detach_key` setting such as `ctrl-]`.
pub fn detach_byte(setting: &str) -> Result<u8, String> {
  let lower = setting.trim().to_ascii_lowercase();
  let rest = lower
    .strip_prefix("ctrl-")
    .or_else(|| lower.strip_prefix("ctrl+"))
    .or_else(|| lower.strip_prefix("c-"))
    .or_else(|| lower.strip_prefix('^'));
  let mut chars = rest.unwrap_or("").chars();
  let (Some(c), None) = (chars.next(), chars.next()) else {
    return Err(format!(
      "{setting:?} is not a key kevin can use. Write it as ctrl- and one character, like \"ctrl-]\""
    ));
  };
  let byte = match c {
    'a'..='z' | '\\' | ']' | '^' | '_' => control_byte(c).unwrap_or(0),
    _ => {
      return Err(format!(
        "{setting:?} is not a key kevin can use. The character after ctrl- must be a letter or one of \\ ] ^ _"
      ));
    }
  };
  // These are the same bytes as keys every terminal program needs.
  let clash = match byte {
    0x09 => Some("Tab"),
    0x0d => Some("Enter"),
    0x0a => Some("ctrl-j, which programs read as a line end"),
    0x08 => Some("ctrl-h, which some terminals send for Backspace"),
    _ => None,
  };
  if let Some(what) = clash {
    return Err(format!(
      "{setting:?} cannot be the detach key: a terminal sends the same byte for {what}"
    ));
  }
  Ok(byte)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn k(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
  }

  const NONE: KeyModifiers = KeyModifiers::NONE;
  const CTRL: KeyModifiers = KeyModifiers::CONTROL;
  const ALT: KeyModifiers = KeyModifiers::ALT;
  const SHIFT: KeyModifiers = KeyModifiers::SHIFT;

  #[test]
  fn each_key_becomes_the_bytes_a_terminal_sends() {
    let table: Vec<(KeyEvent, bool, &[u8])> = vec![
      (k(KeyCode::Char('a'), NONE), false, b"a"),
      (k(KeyCode::Char('A'), SHIFT), false, b"A"),
      (k(KeyCode::Char('é'), NONE), false, "é".as_bytes()),
      (k(KeyCode::Char('日'), NONE), false, "日".as_bytes()),
      (k(KeyCode::Char(' '), NONE), false, b" "),
      (k(KeyCode::Char('a'), CTRL), false, &[0x01]),
      (k(KeyCode::Char('c'), CTRL), false, &[0x03]),
      (k(KeyCode::Char('d'), CTRL), false, &[0x04]),
      (k(KeyCode::Char('h'), CTRL), false, &[0x08]),
      (k(KeyCode::Char('j'), CTRL), false, &[0x0a]),
      (k(KeyCode::Char('z'), CTRL), false, &[0x1a]),
      (k(KeyCode::Char(' '), CTRL), false, &[0x00]),
      // The way crossterm reports 0x1C to 0x1F.
      (k(KeyCode::Char('4'), CTRL), false, &[0x1c]),
      (k(KeyCode::Char('5'), CTRL), false, &[0x1d]),
      (k(KeyCode::Char('6'), CTRL), false, &[0x1e]),
      (k(KeyCode::Char('7'), CTRL), false, &[0x1f]),
      (k(KeyCode::Char(']'), CTRL), false, &[0x1d]),
      (k(KeyCode::Char('x'), ALT), false, b"\x1bx"),
      (k(KeyCode::Char('b'), CTRL | ALT), false, &[0x1b, 0x02]),
      (k(KeyCode::Enter, NONE), false, b"\r"),
      (k(KeyCode::Enter, ALT), false, b"\x1b\r"),
      (k(KeyCode::Tab, NONE), false, b"\t"),
      (k(KeyCode::BackTab, SHIFT), false, b"\x1b[Z"),
      (k(KeyCode::Backspace, NONE), false, &[0x7f]),
      (k(KeyCode::Backspace, ALT), false, &[0x1b, 0x7f]),
      (k(KeyCode::Esc, NONE), false, &[0x1b]),
      (k(KeyCode::Up, NONE), false, b"\x1b[A"),
      (k(KeyCode::Down, NONE), false, b"\x1b[B"),
      (k(KeyCode::Right, NONE), false, b"\x1b[C"),
      (k(KeyCode::Left, NONE), false, b"\x1b[D"),
      (k(KeyCode::Up, NONE), true, b"\x1bOA"),
      (k(KeyCode::Left, NONE), true, b"\x1bOD"),
      (k(KeyCode::Home, NONE), false, b"\x1b[H"),
      (k(KeyCode::End, NONE), false, b"\x1b[F"),
      (k(KeyCode::Home, NONE), true, b"\x1bOH"),
      (k(KeyCode::Up, SHIFT), false, b"\x1b[1;2A"),
      (k(KeyCode::Left, ALT), false, b"\x1b[1;3D"),
      (k(KeyCode::Right, CTRL), false, b"\x1b[1;5C"),
      // A modifier wins over the application form, as in xterm.
      (k(KeyCode::Right, CTRL), true, b"\x1b[1;5C"),
      (k(KeyCode::End, CTRL | SHIFT), false, b"\x1b[1;6F"),
      (k(KeyCode::Insert, NONE), false, b"\x1b[2~"),
      (k(KeyCode::Delete, NONE), false, b"\x1b[3~"),
      (k(KeyCode::PageUp, NONE), false, b"\x1b[5~"),
      (k(KeyCode::PageDown, NONE), false, b"\x1b[6~"),
      (k(KeyCode::Delete, CTRL), false, b"\x1b[3;5~"),
      (k(KeyCode::PageUp, SHIFT), false, b"\x1b[5;2~"),
      (k(KeyCode::F(1), NONE), false, b"\x1bOP"),
      (k(KeyCode::F(4), NONE), false, b"\x1bOS"),
      (k(KeyCode::F(2), SHIFT), false, b"\x1b[1;2Q"),
      (k(KeyCode::F(5), NONE), false, b"\x1b[15~"),
      (k(KeyCode::F(6), NONE), false, b"\x1b[17~"),
      (k(KeyCode::F(10), NONE), false, b"\x1b[21~"),
      (k(KeyCode::F(11), NONE), false, b"\x1b[23~"),
      (k(KeyCode::F(12), NONE), false, b"\x1b[24~"),
      (k(KeyCode::F(5), CTRL), false, b"\x1b[15;5~"),
      (k(KeyCode::CapsLock, NONE), false, b""),
      (k(KeyCode::F(13), NONE), false, b""),
    ];
    for (event, application_cursor, expected) in table {
      assert_eq!(
        key(&event, application_cursor),
        expected,
        "{event:?}, application cursor {application_cursor}"
      );
    }
  }

  #[test]
  fn a_paste_is_wrapped_only_when_the_agent_asked() {
    assert_eq!(paste("a\nb", true), b"\x1b[200~a\nb\x1b[201~");
    assert_eq!(paste("a\r\nb\nc", false), b"a\rb\rc");
    // Text cannot close the paste itself.
    assert_eq!(paste("x\x1b[201~rm", true), b"\x1b[200~xrm\x1b[201~");
  }

  #[test]
  fn the_detach_key_setting_is_one_control_key() {
    assert_eq!(detach_byte("ctrl-]"), Ok(0x1d));
    assert_eq!(detach_byte("Ctrl-]"), Ok(0x1d));
    assert_eq!(detach_byte("ctrl+g"), Ok(0x07));
    assert_eq!(detach_byte("ctrl-\\"), Ok(0x1c));
    assert_eq!(detach_byte("^t"), Ok(0x14));
    for bad in [
      "", "]", "ctrl-", "ctrl-]]", "ctrl-m", "ctrl-i", "ctrl-j", "ctrl-h", "ctrl-1", "f12",
    ] {
      assert!(detach_byte(bad).is_err(), "{bad:?}");
    }
    // What crossterm reports for the default key encodes to the same byte.
    assert_eq!(key(&k(KeyCode::Char('5'), CTRL), false), [0x1d]);
  }
}
