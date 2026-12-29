//! The list of agents, and the rules for their names and numbers.

use crate::manager::agent::Agent;

pub const MAX_NAME: usize = 32;

/// Turns any text into a valid agent name: lowercase letters, digits and
/// single hyphens, at most 32 characters. Returns an empty string when
/// nothing usable is left.
pub fn sanitise(text: &str) -> String {
  let mut out = String::new();
  for c in text.chars() {
    let c = c.to_ascii_lowercase();
    if c.is_ascii_lowercase() || c.is_ascii_digit() {
      out.push(c);
    } else if !out.is_empty() && !out.ends_with('-') {
      out.push('-');
    }
    if out.len() >= MAX_NAME {
      break;
    }
  }
  out.trim_matches('-').to_string()
}

/// Makes a name from the first few words of a task.
pub fn from_task(task: &str) -> String {
  let line = task
    .lines()
    .map(str::trim)
    .find(|l| !l.is_empty() && !l.starts_with("script:"))
    .unwrap_or("");
  let words: Vec<&str> = line.split_whitespace().take(4).collect();
  let mut name = sanitise(&words.join(" "));
  // Cut at a word boundary so the name does not end in half a word.
  if name.len() > 24
    && let Some(cut) = name[..24].rfind('-')
  {
    name.truncate(cut);
  }
  if name.is_empty() {
    "agent".to_string()
  } else {
    name
  }
}

/// Appends `-2`, `-3`, ... until `taken` says the name is free.
pub fn unique(base: &str, taken: impl Fn(&str) -> bool) -> String {
  if !taken(base) {
    return base.to_string();
  }
  for n in 2.. {
    let suffix = format!("-{n}");
    let room = MAX_NAME.saturating_sub(suffix.len());
    let stem = base[..base.len().min(room)].trim_end_matches('-');
    let candidate = format!("{stem}{suffix}");
    if !taken(&candidate) {
      return candidate;
    }
  }
  unreachable!("an unbounded search always finds a free name")
}

#[derive(Default)]
pub struct Registry {
  /// In spawn order.
  pub agents: Vec<Agent>,
  next_id: u64,
}

impl Registry {
  pub fn next_id(&mut self) -> u64 {
    self.next_id += 1;
    self.next_id
  }

  /// The lowest number no listed agent has. Numbers never change once given
  /// (plan D7), so a digit key always means the same agent.
  pub fn free_number(&self) -> usize {
    (1..)
      .find(|n| self.agents.iter().all(|a| a.number != *n))
      .unwrap_or(1)
  }

  pub fn by_name(&self, name: &str) -> Option<&Agent> {
    self.agents.iter().rev().find(|a| a.name == name)
  }

  pub fn by_name_mut(&mut self, name: &str) -> Option<&mut Agent> {
    self.agents.iter_mut().rev().find(|a| a.name == name)
  }

  pub fn by_id(&self, id: u64) -> Option<&Agent> {
    self.agents.iter().find(|a| a.id == id)
  }

  pub fn by_id_mut(&mut self, id: u64) -> Option<&mut Agent> {
    self.agents.iter_mut().find(|a| a.id == id)
  }

  /// How many agents are still doing their task.
  pub fn running(&self) -> usize {
    self
      .agents
      .iter()
      .filter(|a| a.state().is_running())
      .count()
  }

  pub fn names(&self) -> Vec<String> {
    self.agents.iter().map(|a| a.name.clone()).collect()
  }

  pub fn remove(&mut self, id: u64) -> Option<Agent> {
    let index = self.agents.iter().position(|a| a.id == id)?;
    Some(self.agents.remove(index))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn names_are_cleaned_up() {
    assert_eq!(sanitise("uart-timeout"), "uart-timeout");
    assert_eq!(sanitise("  UART  Timeout!! "), "uart-timeout");
    assert_eq!(sanitise("a__b--c"), "a-b-c");
    assert_eq!(sanitise("---"), "");
    assert_eq!(sanitise("日本語"), "");
    let long = sanitise(&"x".repeat(80));
    assert_eq!(long.len(), MAX_NAME);
    assert!(sanitise("abcdefghij-abcdefghij-abcdefghij-abcdefghij").len() <= MAX_NAME);
    assert!(!sanitise("abcdefghij-abcdefghij-abcdefghij-abcdefghij").ends_with('-'));
  }

  #[test]
  fn names_come_from_the_task() {
    assert_eq!(
      from_task("Trace the UART timeout in the telemetry task"),
      "trace-the-uart-timeout"
    );
    assert_eq!(from_task("\n\nscript: work:1\nClean up!"), "clean-up");
    assert_eq!(from_task("???"), "agent");
    assert_eq!(from_task(""), "agent");
    assert!(
      from_task("Supercalifragilistic expialidocious antidisestablishment words").len() <= 24
    );
  }

  #[test]
  fn clashes_get_a_number() {
    let taken = ["uart", "uart-2"];
    assert_eq!(unique("free", |n| taken.contains(&n)), "free");
    assert_eq!(unique("uart", |n| taken.contains(&n)), "uart-3");
    let long = "a".repeat(MAX_NAME);
    let next = unique(&long, |n| n == long);
    assert_eq!(next.len(), MAX_NAME);
    assert!(next.ends_with("-2"));
  }
}
