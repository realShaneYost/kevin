//! The socket protocol between the manager and its clients (the CLI and the
//! MCP shim): newline-delimited JSON over a Unix socket, one request and one
//! response per connection (spec section 6.3).

pub mod client;
pub mod server;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::manager::status::State;

/// What a client can ask for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
  Spawn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    task: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    claims: Vec<String>,
  },
  List,
  Result {
    name: String,
  },
  /// Writes text to an agent's terminal as if it had been typed.
  Send {
    name: String,
    text: String,
  },
  Close {
    name: String,
  },
  /// The agent's Screen as plain text.
  Dump {
    name: String,
  },
  /// "Is a manager there?"
  Ping,
  /// The MCP shim was initialised by its client.
  Hello,
  /// The MCP shim is going away.
  Bye,
}

/// One request line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
  #[serde(flatten)]
  pub op: Op,
  /// The client's process id, for the recursion guard.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub pid: Option<u32>,
  /// `"mcp"` when the request comes through the shim.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub via: Option<String>,
}

/// One agent as the `list` reply describes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentInfo {
  pub name: String,
  pub number: usize,
  pub state: State,
  pub task: String,
  pub running_secs: u64,
  pub last_output_secs: u64,
  pub findings_path: String,
  #[serde(default)]
  pub claims: Vec<String>,
  #[serde(default)]
  pub pid: Option<u32>,
  #[serde(default)]
  pub exit_code: Option<i32>,
  #[serde(default)]
  pub note: Option<String>,
}

/// A failure reply.
pub fn error(message: impl Into<String>) -> Value {
  json!({"ok": false, "error": message.into()})
}

/// Pulls the error text out of a failure reply.
pub fn error_of(reply: &Value) -> Option<String> {
  if reply.get("ok").and_then(Value::as_bool) == Some(true) {
    return None;
  }
  Some(
    reply
      .get("error")
      .and_then(Value::as_str)
      .unwrap_or("the manager sent a reply kevin does not understand")
      .to_string(),
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_spec_examples_parse() {
    let spawn: Request =
      serde_json::from_str(r#"{"op": "spawn", "name": "uart-timeout", "task": "...", "claims": ["projects/telemetry/uart.md"]}"#).unwrap();
    assert_eq!(
      spawn.op,
      Op::Spawn {
        name: Some("uart-timeout".into()),
        task: "...".into(),
        claims: vec!["projects/telemetry/uart.md".into()]
      }
    );
    assert_eq!(
      serde_json::from_str::<Request>(r#"{"op": "list"}"#)
        .unwrap()
        .op,
      Op::List
    );
    assert_eq!(
      serde_json::from_str::<Request>(r#"{"op": "result", "name": "uart-timeout"}"#)
        .unwrap()
        .op,
      Op::Result {
        name: "uart-timeout".into()
      }
    );
    assert_eq!(
      serde_json::from_str::<Request>(r#"{"op": "send", "name": "uart-timeout", "text": "3\r"}"#)
        .unwrap()
        .op,
      Op::Send {
        name: "uart-timeout".into(),
        text: "3\r".into()
      }
    );
    assert_eq!(
      serde_json::from_str::<Request>(r#"{"op": "close", "name": "uart-timeout"}"#)
        .unwrap()
        .op,
      Op::Close {
        name: "uart-timeout".into()
      }
    );
    assert!(serde_json::from_str::<Request>(r#"{"op": "explode"}"#).is_err());
    assert!(
      serde_json::from_str::<Request>(r#"{"op": "spawn"}"#).is_err(),
      "a spawn needs a task"
    );
  }

  #[test]
  fn requests_round_trip_with_pid_and_via() {
    let request = Request {
      op: Op::Spawn {
        name: None,
        task: "do it".into(),
        claims: vec![],
      },
      pid: Some(42),
      via: Some("mcp".into()),
    };
    let line = serde_json::to_string(&request).unwrap();
    assert_eq!(
      line,
      r#"{"op":"spawn","task":"do it","pid":42,"via":"mcp"}"#
    );
    assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), request);
    let ping = serde_json::to_string(&Request {
      op: Op::Ping,
      pid: None,
      via: None,
    })
    .unwrap();
    assert_eq!(ping, r#"{"op":"ping"}"#);
  }

  #[test]
  fn errors() {
    assert_eq!(
      error_of(&error("no agent named x")),
      Some("no agent named x".to_string())
    );
    assert_eq!(error_of(&json!({"ok": true})), None);
    assert!(error_of(&json!({"weird": 1})).is_some());
  }
}
