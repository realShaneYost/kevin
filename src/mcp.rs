//! `kevin mcp`: the stdio MCP server the main session's agent CLI starts.
//!
//! It is a thin shim. It reads JSON-RPC 2.0 messages from stdin, one per
//! line, and answers on stdout. Each tool call becomes one request on the
//! manager's socket. It holds no state and logs to stderr only, because
//! stdout belongs to the protocol.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::config::Loaded;
use crate::ipc::client::{self, CallError};
use crate::ipc::{self, Op};
use crate::report;

/// What the shim answers when the client names no protocol version.
const DEFAULT_PROTOCOL: &str = "2024-11-05";

/// The three tools. The description strings are the wording of the design
/// spec, section 9, word for word: they are how the main session's model
/// learns the rules. A test compares them with docs/DESIGN.md.
pub fn tools() -> Value {
  json!([
    {
      "name": "spawn_agent",
      "description": "Start a background agent in its own separate session and return immediately. Use this for any task that can run on its own while you keep working with the user. The agent starts with no memory of this conversation: it only knows what you put in `task`. So write the task as a complete brief. Name the exact files or notes to work on, and point to any notes it should read first for background (for example today's journal entry or a project note) by path. This call does not wait for the work. Do not poll list_agents waiting for the agent to finish, and do not wait for it. Go straight back to the user. The user watches agents in their own pane and will tell you when to fetch a result.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "task": {"type": "string", "description": "The complete brief for the agent."},
          "name": {"type": "string", "description": "Optional short name, lowercase words joined by hyphens, like uart-timeout. One is made from the task if omitted."},
          "claims": {"type": "array", "items": {"type": "string"}, "description": "Optional vault-relative paths of notes or files the agent will edit."}
        },
        "required": ["task"]
      }
    },
    {
      "name": "list_agents",
      "description": "List the background agents and their current state. Call this when the user asks what is running or what has finished. Do not call it in a loop to wait for an agent.",
      "inputSchema": {"type": "object", "properties": {}}
    },
    {
      "name": "get_result",
      "description": "Fetch what a background agent found. If the agent has finished, this returns its findings file. If it has not, this says so and shows its current state and the last few lines of its screen. Only call this when you need the result for what the user is asking now.",
      "inputSchema": {
        "type": "object",
        "properties": {"name": {"type": "string", "description": "The agent's name."}},
        "required": ["name"]
      }
    }
  ])
}

/// What the shim needs to know about where it runs.
pub struct Shim {
  /// The manager's socket, or why the config could not be read.
  pub socket: Result<PathBuf, String>,
  /// The agent this shim runs inside, if any (`KEVIN_AGENT`).
  pub inside_agent: Option<String>,
}

impl Shim {
  pub fn from_env(loaded: Result<Loaded, String>) -> Shim {
    Shim {
      socket: loaded.map(|l| l.socket_path()),
      inside_agent: std::env::var("KEVIN_AGENT")
        .ok()
        .filter(|name| !name.is_empty()),
    }
  }

  fn call(&self, op: Op) -> Result<Value, String> {
    let socket = self
      .socket
      .as_ref()
      .map_err(|e| format!("kevin cannot read its config file: {e}"))?;
    let reply = client::call(socket, op, Some("mcp")).map_err(|e| e.to_string())?;
    match ipc::error_of(&reply) {
      Some(error) => Err(error),
      None => Ok(reply),
    }
  }

  /// Tells the manager that a client has initialised this shim (plan D9).
  /// Nothing depends on the answer.
  fn notify(&self, op: Op) {
    if self.inside_agent.is_none()
      && let Ok(socket) = &self.socket
    {
      match client::call(socket, op, Some("mcp")) {
        Ok(_) | Err(CallError::NotRunning) => {}
        Err(e) => eprintln!("kevin mcp: {e}"),
      }
    }
  }

  /// Runs one tool. `Err` is a sentence the model can act on.
  fn run_tool(&self, name: &str, args: &Value) -> Result<String, String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::to_string);
    match name {
      "spawn_agent" => {
        let task = text("task")
          .filter(|t| !t.trim().is_empty())
          .ok_or("spawn_agent needs a `task`: the complete brief for the agent.")?;
        let claims = match args.get("claims") {
          None | Some(Value::Null) => Vec::new(),
          Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
          Some(_) => return Err("`claims` must be a list of paths.".to_string()),
        };
        self
          .call(Op::Spawn {
            name: text("name"),
            task,
            claims,
          })
          .map(|reply| report::spawned(&reply))
      }
      "list_agents" => self.call(Op::List).map(|reply| report::list(&reply)),
      "get_result" => {
        let name = text("name")
          .filter(|n| !n.trim().is_empty())
          .ok_or("get_result needs a `name`: the agent's name.")?;
        let name = name.trim().to_string();
        self
          .call(Op::Result { name: name.clone() })
          .map(|reply| report::result(&reply, &name))
      }
      other => Err(format!("kevin has no tool named {other}.")),
    }
  }

  /// Answers one line. `None` means there is nothing to send back.
  pub fn handle_line(&self, line: &str) -> Option<Value> {
    let message: Value = match serde_json::from_str(line) {
      Ok(message) => message,
      Err(e) => return Some(error(Value::Null, -32700, &format!("Parse error: {e}"))),
    };
    let id = message.get("id").cloned();
    let Some(method) = message.get("method").and_then(Value::as_str) else {
      // A response to something we never asked, or not a request at all.
      return match id {
        Some(id) if message.get("result").is_none() && message.get("error").is_none() => {
          Some(error(id, -32600, "Invalid request: no method"))
        }
        _ => None,
      };
    };
    // A message without an id is a notification and never gets an answer.
    let id = id?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
      "initialize" => {
        self.notify(Op::Hello);
        let version = params
          .get("protocolVersion")
          .and_then(Value::as_str)
          .unwrap_or(DEFAULT_PROTOCOL);
        json!({
          "protocolVersion": version,
          "capabilities": {"tools": {}},
          "serverInfo": {"name": "kevin", "version": env!("CARGO_PKG_VERSION")},
        })
      }
      "ping" => json!({}),
      "tools/list" => {
        // The recursion guard (spec 9.5): inside an agent there are no tools.
        let list = if self.inside_agent.is_some() {
          json!([])
        } else {
          tools()
        };
        json!({"tools": list})
      }
      "tools/call" => {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
          return Some(error(
            id,
            -32602,
            "Invalid params: tools/call needs a tool name",
          ));
        };
        let no_args = json!({});
        let args = params
          .get("arguments")
          .filter(|a| a.is_object())
          .unwrap_or(&no_args);
        let outcome = match &self.inside_agent {
          Some(agent) => Err(format!(
            "This session is the background agent {agent}, started by kevin. Background agents cannot start or inspect other agents."
          )),
          None => self.run_tool(name, args),
        };
        // Failures are tool results the model can read, not protocol errors (spec 9.4).
        match outcome {
          Ok(text) => json!({"content": [{"type": "text", "text": text}], "isError": false}),
          Err(text) => json!({"content": [{"type": "text", "text": text}], "isError": true}),
        }
      }
      other => return Some(error(id, -32601, &format!("Method not found: {other}"))),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
  }
}

fn error(id: Value, code: i32, message: &str) -> Value {
  json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Serves until stdin closes. Returns the exit code.
pub fn run(loaded: Result<Loaded, String>) -> i32 {
  let shim = Shim::from_env(loaded);
  let stdin = std::io::stdin();
  let mut stdout = std::io::stdout();
  for line in stdin.lock().lines() {
    let Ok(line) = line else {
      break;
    };
    if line.trim().is_empty() {
      continue;
    }
    if let Some(reply) = shim.handle_line(&line) {
      let mut out = reply.to_string();
      out.push('\n');
      if stdout
        .write_all(out.as_bytes())
        .and_then(|_| stdout.flush())
        .is_err()
      {
        break;
      }
    }
  }
  shim.notify(Op::Bye);
  0
}

#[cfg(test)]
mod tests {
  use super::*;

  fn shim(inside: Option<&str>) -> Shim {
    Shim {
      socket: Ok(PathBuf::from("/nonexistent/kevin.sock")),
      inside_agent: inside.map(String::from),
    }
  }

  /// The tool definitions must be the spec's, word for word.
  #[test]
  fn the_tools_are_the_ones_in_the_spec() {
    let spec = include_str!("../docs/DESIGN.md");
    let section =
      &spec[spec.find("## 9. MCP interface").unwrap()..spec.find("## 10. Command line").unwrap()];
    let mut from_spec = Vec::new();
    let mut rest = section;
    while let Some(start) = rest.find("```json\n") {
      let body = &rest[start + 8..];
      let end = body.find("```").unwrap();
      from_spec.push(serde_json::from_str::<Value>(&body[..end]).unwrap());
      rest = &body[end..];
    }
    assert_eq!(from_spec.len(), 3);
    assert_eq!(Value::Array(from_spec), tools());
  }

  #[test]
  fn handshake() {
    let s = shim(None);
    let reply = s.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#).unwrap();
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(reply["result"]["capabilities"], json!({"tools": {}}));
    assert_eq!(reply["result"]["serverInfo"]["name"], "kevin");
    let reply = s
      .handle_line(r#"{"jsonrpc":"2.0","id":"a","method":"initialize"}"#)
      .unwrap();
    assert_eq!(reply["result"]["protocolVersion"], DEFAULT_PROTOCOL);
    assert_eq!(reply["id"], "a");

    assert!(
      s.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_none()
    );
    assert!(
      s.handle_line(
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#
      )
      .is_none()
    );
    assert_eq!(
      s.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#)
        .unwrap()["result"],
      json!({})
    );
  }

  #[test]
  fn protocol_errors() {
    let s = shim(None);
    let reply = s.handle_line("not json").unwrap();
    assert_eq!(reply["error"]["code"], -32700);
    assert_eq!(reply["id"], Value::Null);
    assert_eq!(
      s.handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"resources/list"}"#)
        .unwrap()["error"]["code"],
      -32601
    );
    assert_eq!(
      s.handle_line(r#"{"jsonrpc":"2.0","id":4}"#).unwrap()["error"]["code"],
      -32600
    );
    assert_eq!(
      s.handle_line(r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{}}"#)
        .unwrap()["error"]["code"],
      -32602
    );
    // A response from the client is not ours to answer.
    assert!(
      s.handle_line(r#"{"jsonrpc":"2.0","id":6,"result":{}}"#)
        .is_none()
    );
  }

  #[test]
  fn tool_failures_are_results_not_protocol_errors() {
    let s = shim(None);
    let call = |name: &str, args: Value| {
      let line = json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": name, "arguments": args}});
      s.handle_line(&line.to_string()).unwrap()
    };
    let text = |reply: &Value| {
      reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string()
    };

    // No manager behind the socket.
    for (name, args) in [
      ("list_agents", json!({})),
      ("get_result", json!({"name": "x"})),
      ("spawn_agent", json!({"task": "t"})),
    ] {
      let reply = call(name, args);
      assert_eq!(reply["result"]["isError"], true, "{name}");
      assert_eq!(
        text(&reply),
        "kevin is not running. Ask the user to start it by running \"kevin\" in a terminal pane, then try again."
      );
      assert!(reply.get("error").is_none());
    }
    assert!(text(&call("spawn_agent", json!({}))).contains("needs a `task`"));
    assert!(
      text(&call("spawn_agent", json!({"task": "t", "claims": "one"}))).contains("list of paths")
    );
    assert!(text(&call("get_result", json!({}))).contains("needs a `name`"));
    assert_eq!(
      text(&call("launch_missiles", json!({}))),
      "kevin has no tool named launch_missiles."
    );
  }

  #[test]
  fn inside_an_agent_there_are_no_tools() {
    let s = shim(Some("uart-timeout"));
    let list = s
      .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
      .unwrap();
    assert_eq!(list["result"]["tools"], json!([]));
    let reply = s.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"spawn_agent","arguments":{"task":"more"}}}"#).unwrap();
    assert_eq!(reply["result"]["isError"], true);
    assert!(
      reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("background agent uart-timeout")
    );
    // Outside an agent all three are there.
    let list = shim(None)
      .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
      .unwrap();
    let names: Vec<&str> = list["result"]["tools"]
      .as_array()
      .unwrap()
      .iter()
      .map(|t| t["name"].as_str().unwrap())
      .collect();
    assert_eq!(names, ["spawn_agent", "list_agents", "get_result"]);
  }

  #[test]
  fn a_broken_config_is_reported_in_the_tool_result() {
    let s = Shim {
      socket: Err("unknown key `agnet_cmd`".to_string()),
      inside_agent: None,
    };
    let reply = s
      .handle_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_agents"}}"#,
      )
      .unwrap();
    assert_eq!(reply["result"]["isError"], true);
    assert_eq!(
      reply["result"]["content"][0]["text"],
      "kevin cannot read its config file: unknown key `agnet_cmd`"
    );
  }
}
