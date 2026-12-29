//! The client subcommands: `spawn`, `list`, `result`, `close`, `send`, `dump`.
//! Each one is a single request on the manager's socket.

use serde_json::Value;

use crate::args::Command;
use crate::config::Loaded;
use crate::ipc::client::{self, CallError};
use crate::ipc::{self, Op};
use crate::report;

/// Runs one client subcommand and returns the exit code.
pub fn run(command: Command, loaded: &Loaded) -> i32 {
  // C9: the same guard the MCP shim has, for agents that use the shell.
  let inside = std::env::var("KEVIN_AGENT")
    .ok()
    .filter(|name| !name.is_empty());
  if let (Some(agent), Command::Spawn { .. } | Command::Send { .. } | Command::Close { .. }) =
    (&inside, &command)
  {
    eprintln!(
      "kevin: this is running inside the agent {agent}. Agents cannot start, close or type into agents."
    );
    return 1;
  }
  let socket = loaded.socket_path();
  let call = |op: Op| -> Result<Value, String> {
    let reply = client::call(&socket, op, None).map_err(|e| match e {
      CallError::NotRunning => {
        "kevin is not running. Start it by running \"kevin\" in a terminal pane.".to_string()
      }
      other => other.to_string(),
    })?;
    match ipc::error_of(&reply) {
      Some(error) => Err(error),
      None => Ok(reply),
    }
  };
  let outcome = match command {
    Command::Spawn { name, claims, task } => {
      call(Op::Spawn { name, task, claims }).map(|r| report::spawned(&r))
    }
    Command::List { json } => call(Op::List).map(|r| {
      if json {
        serde_json::to_string_pretty(&r["agents"]).unwrap_or_default()
      } else {
        report::list(&r)
      }
    }),
    Command::Result { name } => call(Op::Result { name: name.clone() })
      .map(|r| report::result(&r, &name, loaded.config.mcp.result_max_bytes)),
    Command::Close { name } => {
      call(Op::Close { name }).map(|r| r["message"].as_str().unwrap_or("ok").to_string())
    }
    Command::Send { name, text } => call(Op::Send { name, text }).map(|_| String::new()),
    Command::Dump { name } => call(Op::Dump { name }).map(|r| {
      let lines: Vec<&str> = r["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
      lines.join("\n")
    }),
    other => Err(format!("{other:?} is not a client command")),
  };
  match outcome {
    Ok(text) => {
      if !text.is_empty() {
        println!("{}", text.trim_end_matches('\n'));
      }
      0
    }
    Err(error) => {
      eprintln!("kevin: {error}");
      1
    }
  }
}
