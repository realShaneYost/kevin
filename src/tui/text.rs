//! Fitting text into cells.

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn width(text: &str) -> usize {
  UnicodeWidthStr::width(text)
}

/// Replaces tabs and control characters, which would break a layout.
pub fn clean(text: &str) -> String {
  text
    .chars()
    .map(|c| if c.is_control() { ' ' } else { c })
    .collect()
}

/// Cuts text to a width, ending in an ellipsis when something was cut.
pub fn fit(text: &str, max: usize) -> String {
  if width(text) <= max {
    return text.to_string();
  }
  if max == 0 {
    return String::new();
  }
  let mut out = String::new();
  let mut used = 0;
  for c in text.chars() {
    let w = c.width().unwrap_or(0);
    if used + w > max - 1 {
      break;
    }
    out.push(c);
    used += w;
  }
  out.push('…');
  out
}

/// Wraps text at word boundaries. With more than `max_lines` lines, the last
/// one ends in an ellipsis.
pub fn wrap(text: &str, max: usize, max_lines: usize) -> Vec<String> {
  let mut lines: Vec<String> = Vec::new();
  if max == 0 || max_lines == 0 {
    return lines;
  }
  for paragraph in text.lines() {
    let mut line = String::new();
    for word in paragraph.split_whitespace() {
      let mut word = word.to_string();
      loop {
        let gap = usize::from(!line.is_empty());
        if width(&line) + gap + width(&word) <= max {
          if gap == 1 {
            line.push(' ');
          }
          line.push_str(&word);
          break;
        }
        if line.is_empty() {
          // A word longer than the line: break it.
          let mut head = String::new();
          let mut used = 0;
          let mut rest = String::new();
          for c in word.chars() {
            let w = c.width().unwrap_or(0);
            if rest.is_empty() && used + w <= max {
              head.push(c);
              used += w;
            } else {
              rest.push(c);
            }
          }
          lines.push(head);
          word = rest;
          if word.is_empty() {
            break;
          }
        } else {
          lines.push(std::mem::take(&mut line));
        }
      }
    }
    lines.push(line);
  }
  while lines.last().is_some_and(|l| l.is_empty()) {
    lines.pop();
  }
  if lines.len() > max_lines {
    lines.truncate(max_lines);
    if let Some(last) = lines.last_mut() {
      *last = fit(&format!("{last} …"), max);
      if !last.ends_with('…') {
        last.push('…');
      }
    }
  }
  lines
}

/// "45s", "12m", "6h 42m".
pub fn rough_span(secs: u64) -> String {
  match secs {
    0..60 => format!("{secs}s"),
    60..3600 => format!("{}m", secs / 60),
    _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
  }
}

/// CPU in percent of one core: "3%", "250%".
pub fn percent(value: f32) -> String {
  format!("{}%", value.max(0.0).round() as u64)
}

/// An amount of memory: "640 KB", "212 MB", "1.4 GB".
pub fn bytes(n: u64) -> String {
  const KB: f64 = 1024.0;
  let n = n as f64;
  if n >= KB * KB * KB {
    format!("{:.1} GB", n / (KB * KB * KB))
  } else if n >= KB * KB {
    format!("{:.0} MB", n / (KB * KB))
  } else {
    format!("{:.0} KB", n / KB)
  }
}

/// A whole number with thousands separators: "1,284".
pub fn count(n: u64) -> String {
  let digits = n.to_string();
  let mut out = String::new();
  for (i, digit) in digits.chars().enumerate() {
    if i > 0 && (digits.len() - i).is_multiple_of(3) {
      out.push(',');
    }
    out.push(digit);
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn numbers() {
    assert_eq!(percent(2.6), "3%");
    assert_eq!(percent(0.2), "0%");
    assert_eq!(percent(251.0), "251%");
    assert_eq!(bytes(640 * 1024), "640 KB");
    assert_eq!(bytes(212 * 1024 * 1024), "212 MB");
    assert_eq!(bytes(1503238553), "1.4 GB");
    assert_eq!(bytes(0), "0 KB");
    assert_eq!(count(0), "0");
    assert_eq!(count(999), "999");
    assert_eq!(count(1284), "1,284");
    assert_eq!(count(1234567), "1,234,567");
  }

  #[test]
  fn fits() {
    assert_eq!(fit("hello", 5), "hello");
    assert_eq!(fit("hello world", 6), "hello…");
    assert_eq!(fit("hello", 0), "");
    assert_eq!(fit("日本語のテキスト", 5), "日本…");
    assert_eq!(width(&fit("日本語のテキスト", 6)), 5);
  }

  #[test]
  fn wraps() {
    assert_eq!(
      wrap("one two three four", 9, 4),
      ["one two", "three", "four"]
    );
    assert_eq!(wrap("one two three four", 9, 2), ["one two", "three …"]);
    assert_eq!(wrap("abcdefghij", 4, 5), ["abcd", "efgh", "ij"]);
    assert_eq!(wrap("a\n\nb", 10, 5), ["a", "", "b"]);
    assert_eq!(wrap("", 10, 5), Vec::<String>::new());
    assert_eq!(wrap("exactly", 7, 1), ["exactly"]);
    for line in wrap("one two three four five six seven", 9, 2) {
      assert!(width(&line) <= 9, "{line:?}");
    }
  }

  #[test]
  fn spans_and_cleaning() {
    assert_eq!(rough_span(45), "45s");
    assert_eq!(rough_span(12 * 60 + 5), "12m");
    assert_eq!(rough_span(6 * 3600 + 42 * 60), "6h 42m");
    assert_eq!(clean("a\tb\x1b[0m"), "a b [0m");
  }
}
