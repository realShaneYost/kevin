//! The file writer behind the `log` macros.
//!
//! The manager owns the terminal, so nothing may be printed there. Log lines
//! go to `~/.kevin/kevin.log`. A log over 5 MB is moved to `kevin.log.1` at
//! startup.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;

const ROTATE_AT_BYTES: u64 = 5 * 1024 * 1024;

struct FileLogger {
  file: Mutex<File>,
}

impl log::Log for FileLogger {
  fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
    metadata.level() <= log::max_level()
  }

  fn log(&self, record: &log::Record<'_>) {
    if !self.enabled(record.metadata()) {
      return;
    }
    let now = jiff::ZonedDateTime::now();
    let line = format!(
      "{}.{:03} {:5} {}: {}\n",
      now.strftime("%Y-%m-%d %H:%M:%S"),
      now.millisecond(),
      record.level(),
      record.target().trim_start_matches("kevin::"),
      record.args()
    );
    if let Ok(mut file) = self.file.lock() {
      let _ = file.write_all(line.as_bytes());
    }
  }

  fn flush(&self) {
    if let Ok(mut file) = self.file.lock() {
      let _ = file.flush();
    }
  }
}

/// Starts logging to `path`. The level comes from `KEVIN_LOG` (`error`,
/// `warn`, `info`, `debug`, `trace`) and defaults to `info`.
pub fn init(path: &Path) -> io::Result<()> {
  if let Some(dir) = path.parent() {
    crate::paths::ensure_private_dir(dir)?;
  }
  if fs::metadata(path)
    .map(|m| m.len() > ROTATE_AT_BYTES)
    .unwrap_or(false)
  {
    let mut old = path.as_os_str().to_owned();
    old.push(".1");
    let _ = fs::rename(path, old);
  }
  let file = OpenOptions::new().create(true).append(true).open(path)?;
  let _ = crate::paths::make_private(path);
  let level = match std::env::var("KEVIN_LOG")
    .unwrap_or_default()
    .to_ascii_lowercase()
    .as_str()
  {
    "error" => log::LevelFilter::Error,
    "warn" => log::LevelFilter::Warn,
    "debug" => log::LevelFilter::Debug,
    "trace" => log::LevelFilter::Trace,
    _ => log::LevelFilter::Info,
  };
  log::set_boxed_logger(Box::new(FileLogger {
    file: Mutex::new(file),
  }))
  .map_err(io::Error::other)?;
  log::set_max_level(level);
  Ok(())
}
