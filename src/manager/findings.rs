//! Findings files: where they go, noticing that one is finished, reading them.
//!
//! The agent writes its findings file. Kevin only tells it the path, watches
//! for the file with `stat` on each tick, and reads it when asked.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// `YYYY-MM-DD-<agent name>.md`
pub fn file_name(date: &str, agent: &str) -> String {
  format!("{date}-{agent}.md")
}

/// A file's time of change and length. A different pair means it was written again.
pub type Stamp = (SystemTime, u64);

pub fn stamp(path: &Path) -> Option<Stamp> {
  let meta = fs::metadata(path).ok()?;
  Some((meta.modified().ok()?, meta.len()))
}

/// Decides when an agent's findings file counts as finished: it exists, it
/// was written after the agent started, and it has stopped changing for the
/// grace period.
#[derive(Debug, Default)]
pub struct Watch {
  /// The file's (modified time, length) as last seen, and when that was first seen.
  seen: Option<((SystemTime, u64), Duration)>,
}

impl Watch {
  /// `now` is the manager's clock. Returns true once the file is finished.
  pub fn check(
    &mut self,
    path: &Path,
    agent_started: SystemTime,
    now: Duration,
    grace: Duration,
  ) -> bool {
    let Ok(meta) = fs::metadata(path) else {
      self.seen = None;
      return false;
    };
    let Ok(modified) = meta.modified() else {
      return false;
    };
    // A file from before this agent started is not this agent's result.
    // Two seconds of slack cover file systems with coarse timestamps.
    if modified + Duration::from_secs(2) < agent_started {
      return false;
    }
    let signature = (modified, meta.len());
    match self.seen {
      Some((seen, since)) if seen == signature => now.saturating_sub(since) >= grace,
      _ => {
        self.seen = Some((signature, now));
        grace.is_zero()
      }
    }
  }
}

/// Reads a findings file, cut to `max_bytes` at a character boundary.
/// The flag says whether it was cut.
pub fn read_capped(path: &Path, max_bytes: usize) -> io::Result<(String, bool)> {
  let mut bytes = Vec::new();
  fs::File::open(path)?
    .take(max_bytes as u64 + 4)
    .read_to_end(&mut bytes)?;
  let cut = bytes.len() > max_bytes;
  if cut {
    bytes.truncate(max_bytes);
  }
  let mut text = String::from_utf8_lossy(&bytes).into_owned();
  if cut {
    // A character split by the cut shows up as a replacement mark. Drop it.
    while text.ends_with('\u{fffd}') {
      text.pop();
    }
  }
  Ok((text, cut))
}

/// The newest findings file for an agent name, from any day.
pub fn newest_for(dir: &Path, agent: &str) -> Option<PathBuf> {
  let suffix = format!("-{agent}.md");
  let mut best: Option<(SystemTime, PathBuf)> = None;
  for entry in fs::read_dir(dir).ok()?.flatten() {
    let name = entry.file_name();
    let Some(name) = name.to_str() else { continue };
    // The part before the suffix must be exactly a date, so "x-uart" does not match "uart".
    let Some(date) = name.strip_suffix(&suffix) else {
      continue;
    };
    if !looks_like_date(date) {
      continue;
    }
    let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
      continue;
    };
    if best.as_ref().is_none_or(|(when, _)| modified > *when) {
      best = Some((modified, entry.path()));
    }
  }
  best.map(|(_, path)| path)
}

fn looks_like_date(text: &str) -> bool {
  let b = text.as_bytes();
  b.len() == 10
    && b[4] == b'-'
    && b[7] == b'-'
    && b
      .iter()
      .enumerate()
      .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// One row of the dashboard's Findings box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
  pub file_name: String,
  /// Local time of the last change, `HH:MM`.
  pub clock: String,
  /// The file's first line that is not empty.
  pub summary: String,
}

/// The newest findings files, newest first.
pub fn newest(dir: &Path, limit: usize) -> Vec<Item> {
  let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
  if let Ok(entries) = fs::read_dir(dir) {
    for entry in entries.flatten() {
      let path = entry.path();
      if path.extension().is_some_and(|e| e == "md")
        && let Ok(modified) = entry.metadata().and_then(|m| m.modified())
      {
        found.push((modified, path));
      }
    }
  }
  found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
  found
    .into_iter()
    .take(limit)
    .map(|(_, path)| Item {
      file_name: path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default(),
      clock: crate::paths::file_clock_hm(&path),
      summary: first_line(&path),
    })
    .collect()
}

/// A file's first line that is not empty, read from its first 4 KiB.
pub fn first_line(path: &Path) -> String {
  let Ok((text, _)) = read_capped(path, 4096) else {
    return String::new();
  };
  text
    .lines()
    .map(str::trim)
    .find(|l| !l.is_empty())
    .unwrap_or("")
    .to_string()
}

/// A signature of the directory that changes when a file is added, removed
/// or rewritten. Lets the manager re-read the list only when needed.
pub fn dir_signature(dir: &Path) -> u64 {
  let mut total: u64 = 0;
  if let Ok(entries) = fs::read_dir(dir) {
    for entry in entries.flatten() {
      if let Ok(meta) = entry.metadata() {
        let stamp = meta
          .modified()
          .ok()
          .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
          .map_or(0, |d| d.as_nanos() as u64);
        total = total.wrapping_mul(31).wrapping_add(stamp ^ meta.len());
      }
      total = total.wrapping_add(entry.file_name().len() as u64 + 1);
    }
  }
  total
}

#[cfg(test)]
mod tests {
  use super::*;

  fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kevin-findings-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
  }

  fn s(secs: u64) -> Duration {
    Duration::from_secs(secs)
  }

  #[test]
  fn a_file_is_finished_once_it_stops_changing() {
    let dir = temp("watch");
    let path = dir.join("2026-12-28-a.md");
    let started = SystemTime::now() - s(1);
    let mut watch = Watch::default();
    assert!(!watch.check(&path, started, s(0), s(5)), "no file yet");
    fs::write(&path, "first").unwrap();
    assert!(!watch.check(&path, started, s(10), s(5)), "just seen");
    assert!(!watch.check(&path, started, s(14), s(5)));
    fs::write(&path, "first, and more").unwrap();
    assert!(
      !watch.check(&path, started, s(15), s(5)),
      "it changed, so the wait starts again"
    );
    assert!(!watch.check(&path, started, s(19), s(5)));
    assert!(watch.check(&path, started, s(20), s(5)));
    fs::remove_dir_all(dir).unwrap();
  }

  #[test]
  fn an_older_file_does_not_count() {
    let dir = temp("old");
    let path = dir.join("2026-12-28-a.md");
    fs::write(&path, "from an earlier run").unwrap();
    let started = SystemTime::now() + s(60);
    let mut watch = Watch::default();
    assert!(!watch.check(&path, started, s(0), s(0)));
    assert!(!watch.check(&path, started, s(100), s(0)));
    // With no grace a fresh file counts at once.
    assert!(Watch::default().check(&path, SystemTime::now() - s(5), s(0), s(0)));
    fs::remove_dir_all(dir).unwrap();
  }

  #[test]
  fn reading_is_capped_at_a_character_boundary() {
    let dir = temp("cap");
    let path = dir.join("f.md");
    fs::write(&path, "héllo wörld").unwrap();
    assert_eq!(
      read_capped(&path, 100).unwrap(),
      ("héllo wörld".to_string(), false)
    );
    // Byte 2 is in the middle of the two-byte "é".
    assert_eq!(read_capped(&path, 2).unwrap(), ("h".to_string(), true));
    assert_eq!(read_capped(&path, 3).unwrap(), ("hé".to_string(), true));
    fs::remove_dir_all(dir).unwrap();
  }

  #[test]
  fn finds_by_name_and_lists_newest_first() {
    let dir = temp("list");
    fs::write(dir.join("2026-12-27-uart.md"), "\n\nOld answer.\nmore\n").unwrap();
    fs::write(dir.join("2026-12-28-x-uart.md"), "Another agent.\n").unwrap();
    fs::write(dir.join("notes.txt"), "not a findings file").unwrap();
    assert_eq!(
      newest_for(&dir, "uart"),
      Some(dir.join("2026-12-27-uart.md"))
    );
    assert_eq!(
      newest_for(&dir, "x-uart"),
      Some(dir.join("2026-12-28-x-uart.md"))
    );
    assert_eq!(newest_for(&dir, "nobody"), None);
    assert_eq!(first_line(&dir.join("2026-12-27-uart.md")), "Old answer.");

    let before = dir_signature(&dir);
    std::thread::sleep(Duration::from_millis(20));
    fs::write(dir.join("2026-12-28-uart.md"), "New answer.\n").unwrap();
    assert_ne!(dir_signature(&dir), before);
    assert_eq!(
      newest_for(&dir, "uart"),
      Some(dir.join("2026-12-28-uart.md"))
    );
    let items = newest(&dir, 2);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].file_name, "2026-12-28-uart.md");
    assert_eq!(items[0].summary, "New answer.");
    assert_eq!(items[0].clock.len(), 5);
    assert_eq!(file_name("2026-12-28", "uart"), "2026-12-28-uart.md");
    fs::remove_dir_all(dir).unwrap();
  }
}
