//! Looking at the process table: who descends from whom, and which
//! processes still carry an agent's tag.
//!
//! Every agent is started with `KEVIN_AGENT_ID=<tag>` in its environment, and
//! everything it starts inherits that. So a process an agent moved into its
//! own session (out of reach of a signal to the agent's process group) can
//! still be found and stopped (plan D3).

use std::collections::HashMap;
use std::ffi::OsString;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub const TAG_VAR: &str = "KEVIN_AGENT_ID";

/// What to read about each process: nothing beyond its id and parent, and
/// no threads. On Linux threads are listed as processes of their own unless
/// asked not to, and a thread carries its process's tag, so each would be
/// counted and signalled as one more tagged process.
fn processes_only() -> ProcessRefreshKind {
  ProcessRefreshKind::nothing().without_tasks()
}

pub struct Procs {
  system: System,
}

impl Procs {
  pub fn new() -> Option<Procs> {
    match System::new() {
      Ok(system) => Some(Procs { system }),
      Err(e) => {
        log::warn!("the process table is not available: {e}");
        None
      }
    }
  }

  fn refresh(&mut self, with_environ: bool) {
    let kind = if with_environ {
      processes_only().with_environ(UpdateKind::Always)
    } else {
      processes_only()
    };
    self
      .system
      .refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
  }

  /// One look at the process table: every tagged process, by tag.
  pub fn tags(&mut self) -> HashMap<String, Vec<u32>> {
    self.refresh(true);
    let prefix = format!("{TAG_VAR}=");
    let me = std::process::id();
    let mut found: HashMap<String, Vec<u32>> = HashMap::new();
    for (pid, process) in self.system.processes() {
      if pid.as_u32() == me {
        continue;
      }
      for entry in process.environ() {
        if let Some(tag) = entry.to_str().and_then(|e| e.strip_prefix(&prefix)) {
          found.entry(tag.to_string()).or_default().push(pid.as_u32());
          break;
        }
      }
    }
    for pids in found.values_mut() {
      pids.sort_unstable();
    }
    found
  }

  /// The ids of all processes that carry this tag in their environment.
  pub fn tagged(&mut self, tag: &str) -> Vec<u32> {
    self.tags().remove(tag).unwrap_or_default()
  }

  /// True when a process with this id exists.
  pub fn exists(&mut self, pid: u32) -> bool {
    let target = [Pid::from_u32(pid)];
    self.system.refresh_processes_specifics(
      ProcessesToUpdate::Some(&target),
      true,
      processes_only(),
    );
    self.system.process(target[0]).is_some()
  }

  /// If `pid` is one of `roots`, descends from one, or carries one of their
  /// tags, returns the index of that root. Used by the recursion guard.
  pub fn inside(&mut self, pid: u32, roots: &[(u32, &str)]) -> Option<usize> {
    self.refresh(false);
    let mut current = Pid::from_u32(pid);
    // The parent chain. The bound guards against a loop in a torn snapshot.
    for _ in 0..64 {
      if let Some(index) = roots.iter().position(|(root, _)| *root == current.as_u32()) {
        return Some(index);
      }
      match self.system.process(current).and_then(|p| p.parent()) {
        Some(parent) if parent != current => current = parent,
        _ => break,
      }
    }
    // A process that left its parent behind still carries the tag.
    let target = [Pid::from_u32(pid)];
    self.system.refresh_processes_specifics(
      ProcessesToUpdate::Some(&target),
      false,
      processes_only().with_environ(UpdateKind::Always),
    );
    let environ = self.system.process(target[0])?.environ();
    roots
      .iter()
      .position(|(_, tag)| environ.contains(&OsString::from(format!("{TAG_VAR}={tag}"))))
  }

  /// `root` and everything below it in the process tree.
  pub fn tree(&mut self, root: u32) -> Vec<u32> {
    self.refresh(false);
    let mut found = vec![root];
    let mut index = 0;
    while index < found.len() {
      let parent = Pid::from_u32(found[index]);
      for (pid, process) in self.system.processes() {
        if process.parent() == Some(parent) && !found.contains(&pid.as_u32()) {
          found.push(pid.as_u32());
        }
      }
      index += 1;
    }
    found
  }
}

/// At most one look at the process table per tick, and only when an agent
/// needs one.
pub struct TagScan<'a> {
  procs: &'a mut Option<Procs>,
  found: Option<HashMap<String, Vec<u32>>>,
}

impl<'a> TagScan<'a> {
  pub fn new(procs: &'a mut Option<Procs>) -> TagScan<'a> {
    TagScan { procs, found: None }
  }

  /// False when the process table cannot be read on this machine.
  pub fn available(&self) -> bool {
    self.procs.is_some()
  }

  /// The processes that carry this tag.
  pub fn pids(&mut self, tag: &str) -> Vec<u32> {
    let Some(procs) = self.procs.as_mut() else {
      return Vec::new();
    };
    self
      .found
      .get_or_insert_with(|| procs.tags())
      .get(tag)
      .cloned()
      .unwrap_or_default()
  }
}
