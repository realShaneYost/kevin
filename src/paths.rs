//! Where kevin keeps its files, plus small path and clock helpers.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The user's home directory, from `HOME`.
pub fn home_dir() -> Option<PathBuf> {
  std::env::var_os("HOME")
    .filter(|h| !h.is_empty())
    .map(PathBuf::from)
}

/// Kevin's own directory: `KEVIN_HOME` if set, otherwise `~/.kevin`.
/// Tests set `KEVIN_HOME` so they never touch the real one.
pub fn kevin_home() -> PathBuf {
  if let Some(dir) = std::env::var_os("KEVIN_HOME").filter(|d| !d.is_empty()) {
    return PathBuf::from(dir);
  }
  home_dir()
    .unwrap_or_else(|| PathBuf::from("."))
    .join(".kevin")
}

pub fn default_socket() -> PathBuf {
  kevin_home().join("kevin.sock")
}

pub fn log_file() -> PathBuf {
  kevin_home().join("kevin.log")
}

pub fn tasks_dir() -> PathBuf {
  kevin_home().join("tasks")
}

pub fn pty_record_dir() -> PathBuf {
  kevin_home().join("pty")
}

/// Where agents write their export files, which token counts are read from.
pub fn usage_dir() -> PathBuf {
  kevin_home().join("usage")
}

/// One line for every agent that has ended: what it used. The totals for
/// the day and the month are added up from it.
pub fn spent_file() -> PathBuf {
  kevin_home().join("spent.jsonl")
}

/// Turns a leading `~` into the home directory.
pub fn expand_tilde(text: &str) -> PathBuf {
  if text == "~" {
    return home_dir().unwrap_or_else(|| PathBuf::from("~"));
  }
  if let Some(rest) = text.strip_prefix("~/")
    && let Some(home) = home_dir()
  {
    return home.join(rest);
  }
  PathBuf::from(text)
}

/// Shows a path with the home directory shortened to `~`.
pub fn display_tilde(path: &Path) -> String {
  if let Some(home) = home_dir()
    && let Ok(rest) = path.strip_prefix(&home)
  {
    return if rest.as_os_str().is_empty() {
      "~".to_string()
    } else {
      format!("~/{}", rest.display())
    };
  }
  path.display().to_string()
}

/// Creates a directory (and its parents) that only the user can enter.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
  if !dir.is_dir() {
    fs::DirBuilder::new()
      .recursive(true)
      .mode(0o700)
      .create(dir)?;
  }
  Ok(())
}

/// Makes a file readable and writable by the user only.
pub fn make_private(file: &Path) -> io::Result<()> {
  fs::set_permissions(file, fs::Permissions::from_mode(0o600))
}

/// Today's local date as `YYYY-MM-DD`.
pub fn today() -> String {
  jiff::ZonedDateTime::now().strftime("%Y-%m-%d").to_string()
}

/// The local time as `HH:MM`.
pub fn clock_hm() -> String {
  jiff::ZonedDateTime::now().strftime("%H:%M").to_string()
}

/// The local time a number of seconds ago, as `HH:MM`.
pub fn clock_hm_ago(secs: u64) -> String {
  let then = jiff::Timestamp::now()
    .checked_sub(jiff::SignedDuration::from_secs(
      secs.min(i64::MAX as u64) as i64
    ))
    .unwrap_or(jiff::Timestamp::UNIX_EPOCH);
  then
    .to_zoned_datetime(jiff::tz::TimeZone::system())
    .strftime("%H:%M")
    .to_string()
}

/// The local time of a file's last change as `HH:MM`, or an empty string.
pub fn file_clock_hm(path: &Path) -> String {
  let Ok(modified) = fs::metadata(path).and_then(|m| m.modified()) else {
    return String::new();
  };
  match jiff::Timestamp::try_from(modified) {
    Ok(ts) => ts
      .to_zoned_datetime(jiff::tz::TimeZone::system())
      .strftime("%H:%M")
      .to_string(),
    Err(_) => String::new(),
  }
}

/// Formats a number of seconds as `M:SS`, or `H:MM:SS` from one hour up.
pub fn clock_span(secs: u64) -> String {
  let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
  if h > 0 {
    format!("{h}:{m:02}:{s:02}")
  } else {
    format!("{m}:{s:02}")
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn spans() {
    assert_eq!(clock_span(0), "0:00");
    assert_eq!(clock_span(190), "3:10");
    assert_eq!(clock_span(708), "11:48");
    assert_eq!(clock_span(6 * 3600 + 42 * 60 + 5), "6:42:05");
  }

  #[test]
  fn tilde() {
    assert_eq!(expand_tilde("/a/b"), PathBuf::from("/a/b"));
    assert_eq!(expand_tilde("rel/x"), PathBuf::from("rel/x"));
    if let Some(home) = home_dir() {
      assert_eq!(expand_tilde("~/notes"), home.join("notes"));
      assert_eq!(display_tilde(&home.join("notes")), "~/notes");
      assert_eq!(display_tilde(&home), "~");
    }
  }

  #[test]
  fn today_looks_like_a_date() {
    let d = today();
    assert_eq!(d.len(), 10);
    assert_eq!(d.as_bytes()[4], b'-');
    assert_eq!(d.as_bytes()[7], b'-');
  }
}
