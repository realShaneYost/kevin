//! The sentences kevin answers with. The command line and the MCP tools
//! share them, so both say the same thing.

use serde_json::Value;

use crate::ipc::AgentInfo;
use crate::manager::status::State;
use crate::paths::clock_span;

fn text_of<'a>(value: &'a Value, key: &str) -> &'a str {
  value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn state_of(value: &Value) -> Option<State> {
  serde_json::from_value(value.get("state")?.clone()).ok()
}

/// The reply to a successful `spawn`.
/// The strings of a JSON list. Anything else in it is left out.
pub fn strings(value: &Value) -> Vec<&str> {
  value
    .as_array()
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .collect()
}

/// What `kevin dump` adds to the Screen text: the agent's state, the lines
/// the waiting patterns look at, and what each pattern makes of them. It is
/// what a person needs to fill in `status.waiting_patterns`.
pub fn dump_notes(reply: &Value) -> String {
  let state = state_of(reply).map_or("?", |s| s.word());
  let mut out = format!(
    "--- {}: {state}, screen {}x{} ---\n",
    text_of(reply, "name"),
    reply["cols"].as_u64().unwrap_or(0),
    reply["rows"].as_u64().unwrap_or(0),
  );
  let scanned = strings(&reply["scanned"]);
  if scanned.is_empty() {
    out.push_str("The screen is empty, so there is nothing for the waiting patterns to look at.\n");
    return out;
  }
  out.push_str(&format!(
    "The waiting patterns look at these lines (the last {} that are not empty):\n",
    scanned.len()
  ));
  for line in &scanned {
    out.push_str(&format!("  | {line}\n"));
  }
  let patterns = reply["patterns"].as_array().cloned().unwrap_or_default();
  if patterns.is_empty() {
    out.push_str(
      "No waiting patterns are set (status.waiting_patterns in the config). docs/TUNING.md says how to write them.\n",
    );
  }
  for pattern in &patterns {
    let verdict = if pattern["matches"].as_bool() == Some(true) {
      "matches "
    } else {
      "no match"
    };
    out.push_str(&format!("  {verdict}  {}\n", text_of(pattern, "pattern")));
  }
  out
}

pub fn spawned(reply: &Value) -> String {
  let agent = &reply["agent"];
  let mut out = format!(
    "Started agent {}. It will write its findings to {}. You do not need to wait for it.",
    text_of(agent, "name"),
    text_of(agent, "findings_path")
  );
  for warning in reply["warnings"]
    .as_array()
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
  {
    out.push('\n');
    out.push_str(warning);
  }
  out
}

/// One line per agent: name, state, running time, time since last output,
/// findings path, first 80 characters of the task.
pub fn list(reply: &Value) -> String {
  let agents: Vec<AgentInfo> = serde_json::from_value(reply["agents"].clone()).unwrap_or_default();
  if agents.is_empty() {
    return "No agents.".to_string();
  }
  let mut lines = Vec::new();
  for a in agents {
    let state = match (&a.note, a.state) {
      (Some(note), State::Exited | State::Failed) => format!("{} ({note})", a.state.word()),
      _ => a.state.word().to_string(),
    };
    let times = if a.state.is_final() {
      format!("ran {}", clock_span(a.running_secs))
    } else {
      format!(
        "running {}, last output {} ago",
        clock_span(a.running_secs),
        clock_span(a.last_output_secs)
      )
    };
    let task: String = a
      .task
      .split_whitespace()
      .collect::<Vec<_>>()
      .join(" ")
      .chars()
      .take(80)
      .collect();
    lines.push(format!(
      "{}  {state}  {times}  {}  {task}",
      a.name, a.findings_path
    ));
  }
  lines.join("\n")
}

/// The reply to `result`: the findings, or where the agent stands.
pub fn result(reply: &Value, name: &str) -> String {
  let path = text_of(reply, "findings_path");
  if reply["finished"].as_bool() == Some(true) {
    if reply["missing"].as_bool() == Some(true) {
      return format!("Agent {name} finished, but its findings file {path} is not there any more.");
    }
    let mut out = text_of(reply, "text").to_string();
    if reply["truncated"].as_bool() == Some(true) {
      let max_bytes = reply["max_bytes"].as_u64().unwrap_or(0);
      out.push_str(&format!(
        "\n\n[Cut at {max_bytes} bytes. The full findings file is {path}.]"
      ));
    }
    return out;
  }
  let state = state_of(reply);
  let note = reply["note"]
    .as_str()
    .map(|n| format!(" ({n})"))
    .unwrap_or_default();
  let mut out = match state {
    Some(State::Exited) => format!("Agent {name} ended without writing findings{note}."),
    Some(State::Failed) => format!("Agent {name} could not be started{note}."),
    Some(state) => format!(
      "Agent {name} has not finished. State: {}. Running {}, last output {} ago.",
      state.word(),
      clock_span(reply["running_secs"].as_u64().unwrap_or(0)),
      clock_span(reply["last_output_secs"].as_u64().unwrap_or(0))
    ),
    None => format!("Agent {name} has not finished."),
  };
  let tail: Vec<&str> = reply["tail"]
    .as_array()
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .collect();
  if !tail.is_empty() {
    out.push_str("\nThe last lines of its screen:\n");
    for line in tail {
      out.push_str("  ");
      out.push_str(line.trim_end());
      out.push('\n');
    }
    out.truncate(out.trim_end().len());
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn spawn_reply_uses_the_spec_sentence() {
    let reply = json!({"ok": true, "agent": {"name": "uart-timeout", "findings_path": "agents/findings/2026-12-28-uart-timeout.md"}, "warnings": []});
    assert_eq!(
      spawned(&reply),
      "Started agent uart-timeout. It will write its findings to agents/findings/2026-12-28-uart-timeout.md. You do not need to wait for it."
    );
    let reply = json!({"agent": {"name": "a", "findings_path": "f.md"}, "warnings": ["Warning: x is already claimed."]});
    assert!(spawned(&reply).ends_with("\nWarning: x is already claimed."));
  }

  #[test]
  fn list_lines() {
    assert_eq!(list(&json!({"ok": true, "agents": []})), "No agents.");
    let reply = json!({"agents": [
      {"name": "uart", "number": 1, "state": "needs_input", "task": "Trace the\nUART  timeout", "running_secs": 708, "last_output_secs": 190, "findings_path": "f/uart.md"},
      {"name": "boom", "number": 2, "state": "exited", "task": "x".repeat(200), "running_secs": 5, "last_output_secs": 0, "findings_path": "f/boom.md", "note": "exit code 3"},
    ]});
    let text = list(&reply);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
      lines[0],
      "uart  needs input  running 11:48, last output 3:10 ago  f/uart.md  Trace the UART timeout"
    );
    assert_eq!(
      lines[1],
      format!(
        "boom  exited (exit code 3)  ran 0:05  f/boom.md  {}",
        "x".repeat(80)
      )
    );
  }

  #[test]
  fn results() {
    let done = json!({"finished": true, "findings_path": "f/a.md", "text": "All good.\n", "truncated": false});
    assert_eq!(result(&done, "a"), "All good.\n");
    let cut = json!({"finished": true, "findings_path": "f/a.md", "text": "All", "truncated": true, "max_bytes": 3});
    assert_eq!(
      result(&cut, "a"),
      "All\n\n[Cut at 3 bytes. The full findings file is f/a.md.]"
    );
    let gone = json!({"finished": true, "findings_path": "f/a.md", "missing": true});
    assert_eq!(
      result(&gone, "a"),
      "Agent a finished, but its findings file f/a.md is not there any more."
    );
    let waiting = json!({"finished": false, "state": "needs_input", "running_secs": 61, "last_output_secs": 7, "tail": ["Which one?  ", "? waiting for input"]});
    assert_eq!(
      result(&waiting, "a"),
      "Agent a has not finished. State: needs input. Running 1:01, last output 0:07 ago.\nThe last lines of its screen:\n  Which one?\n  ? waiting for input"
    );
    let dead = json!({"finished": false, "state": "exited", "note": "exit code 3", "tail": []});
    assert_eq!(
      result(&dead, "a"),
      "Agent a ended without writing findings (exit code 3)."
    );
  }
}
