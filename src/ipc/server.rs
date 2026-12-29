//! The manager's side of the socket.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use serde_json::Value;

use crate::error::{Context, Result};
use crate::fail;
use crate::ipc::{self, Op, Request, client};
use crate::paths;

/// A client gets this long to send its one line.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// And the manager this long to answer it.
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
/// A task of this size is far beyond anything real.
const MAX_REQUEST_BYTES: u64 = 4 * 1024 * 1024;

/// Binds the socket. Refuses when a live manager already answers on it, and
/// removes a stale socket file when nothing answers.
pub fn bind(path: &Path) -> Result<UnixListener> {
  if let Some(dir) = path.parent() {
    paths::ensure_private_dir(dir).context(format!("cannot create {}", dir.display()))?;
  }
  if path.exists() {
    if client::call(path, Op::Ping, None).is_ok() {
      fail!(
        "another kevin is already running on {}. Only one manager per user.",
        path.display()
      );
    }
    std::fs::remove_file(path)
      .context(format!("cannot remove the stale socket {}", path.display()))?;
  }
  let listener =
    UnixListener::bind(path).context(format!("cannot listen on {}", path.display()))?;
  paths::make_private(path).context("cannot restrict the socket to you")?;
  Ok(listener)
}

/// Accepts connections on a thread of its own. Each request is handed to
/// `deliver` together with the channel its reply must be sent on.
pub fn serve(
  listener: UnixListener,
  deliver: impl Fn(Request, Sender<Value>) -> bool + Send + Clone + 'static,
) {
  std::thread::spawn(move || {
    for stream in listener.incoming() {
      match stream {
        Ok(stream) => {
          let deliver = deliver.clone();
          // One short-lived thread per connection: read a line, wait for the reply.
          std::thread::spawn(move || handle(stream, deliver));
        }
        Err(e) => {
          log::warn!("accept failed: {e}");
          std::thread::sleep(Duration::from_millis(100));
        }
      }
    }
  });
}

fn handle(stream: UnixStream, deliver: impl Fn(Request, Sender<Value>) -> bool) {
  let _ = stream.set_read_timeout(Some(REQUEST_TIMEOUT));
  let _ = stream.set_write_timeout(Some(REQUEST_TIMEOUT));
  let mut line = String::new();
  let read = BufReader::new((&stream).take(MAX_REQUEST_BYTES)).read_line(&mut line);
  let reply = match read {
    Err(e) => ipc::error(format!("could not read the request: {e}")),
    Ok(_) if line.trim().is_empty() => return,
    Ok(_) => match serde_json::from_str::<Request>(line.trim()) {
      Err(e) => ipc::error(format!("bad request: {e}")),
      Ok(request) => {
        let (tx, rx) = mpsc::channel();
        if !deliver(request, tx) {
          ipc::error("kevin is shutting down")
        } else {
          rx.recv_timeout(REPLY_TIMEOUT)
            .unwrap_or_else(|_| ipc::error("kevin did not answer in time"))
        }
      }
    },
  };
  let mut out = reply.to_string();
  out.push('\n');
  let _ = (&stream).write_all(out.as_bytes());
}
