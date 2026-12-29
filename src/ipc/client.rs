//! The client's side of the socket: one request, one reply.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::ipc::{Op, Request};

/// What the spec asks the MCP shim to say when no manager answers.
pub const NOT_RUNNING: &str = "kevin is not running. Ask the user to start it by running \"kevin\" in a terminal pane, then try again.";

#[derive(Debug)]
pub enum CallError {
  /// Nothing is listening on the socket.
  NotRunning,
  /// The manager is there but the exchange failed.
  Failed(String),
}

impl std::fmt::Display for CallError {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      CallError::NotRunning => f.write_str(NOT_RUNNING),
      CallError::Failed(reason) => write!(f, "could not talk to kevin: {reason}"),
    }
  }
}

/// Sends one request to the manager and returns its reply.
pub fn call(socket: &Path, op: Op, via: Option<&str>) -> Result<Value, CallError> {
  let request = Request {
    op,
    pid: Some(std::process::id()),
    via: via.map(String::from),
  };
  send(socket, &request)
}

/// Sends a request exactly as given.
pub fn send(socket: &Path, request: &Request) -> Result<Value, CallError> {
  let stream = UnixStream::connect(socket).map_err(|e| match e.kind() {
    ErrorKind::NotFound | ErrorKind::ConnectionRefused => CallError::NotRunning,
    _ => CallError::Failed(format!("{}: {e}", socket.display())),
  })?;
  let failed = |e: std::io::Error| CallError::Failed(e.to_string());
  stream
    .set_read_timeout(Some(Duration::from_secs(35)))
    .map_err(failed)?;
  stream
    .set_write_timeout(Some(Duration::from_secs(5)))
    .map_err(failed)?;

  let mut line = serde_json::to_string(request).map_err(|e| CallError::Failed(e.to_string()))?;
  line.push('\n');
  (&stream).write_all(line.as_bytes()).map_err(failed)?;

  let mut reply = String::new();
  BufReader::new(&stream)
    .read_line(&mut reply)
    .map_err(failed)?;
  if reply.trim().is_empty() {
    return Err(CallError::Failed(
      "the manager closed the connection without a reply".to_string(),
    ));
  }
  serde_json::from_str(reply.trim())
    .map_err(|e| CallError::Failed(format!("unreadable reply: {e}")))
}
