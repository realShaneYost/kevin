//! The sampler thread: every two seconds it reads the process table and
//! reports each agent's CPU, memory and number of child processes, plus the
//! machine's totals (spec section 14).
//!
//! It has its own view of the process table, so a slow read never holds up
//! the main loop. It reads this machine's process table and nothing else.

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::manager::Event;

/// One agent to measure: its id in the registry and its process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watch {
  pub id: u64,
  pub pid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgentSample {
  pub id: u64,
  /// The agent's process and everything below it, in percent of one core.
  /// Two busy cores read 200.
  pub cpu: f32,
  /// The same processes' resident memory, in bytes.
  pub rss: u64,
  /// Processes below the agent's own.
  pub children: u32,
}

/// The whole machine. Under WSL that is the WSL instance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Machine {
  /// Percent of all cores together, 0 to 100.
  pub cpu: f32,
  pub mem_used: u64,
  pub mem_total: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
  pub agents: Vec<AgentSample>,
  pub machine: Machine,
}

pub struct Sampler {
  watch: Sender<Vec<Watch>>,
  sent: Vec<Watch>,
}

impl Sampler {
  /// Starts the thread. It ends when the manager does.
  pub fn start(events: Sender<Event>, every: Duration) -> Sampler {
    let (watch, inbox) = mpsc::channel::<Vec<Watch>>();
    std::thread::spawn(move || {
      let mut system = match System::new() {
        Ok(system) => system,
        Err(e) => {
          log::warn!("no CPU and memory figures: the process table is not available: {e}");
          return;
        }
      };
      let mut watched: Vec<Watch> = Vec::new();
      let mut due = Instant::now() + every;
      loop {
        match inbox.recv_timeout(due.saturating_duration_since(Instant::now())) {
          Ok(list) => {
            // CPU is the difference between two reads. A first read now
            // gives a new agent a figure at the next sample.
            if list.iter().any(|w| !watched.contains(w)) {
              read_processes(&mut system);
            }
            watched = list;
            continue;
          }
          Err(RecvTimeoutError::Timeout) => {}
          Err(RecvTimeoutError::Disconnected) => return,
        }
        due = Instant::now() + every;
        system.refresh_cpu_usage();
        system.refresh_memory();
        let machine = Machine {
          cpu: system.global_cpu_usage(),
          mem_used: system.used_memory(),
          mem_total: system.total_memory(),
        };
        // With no agent running the process table is left alone.
        let agents = if watched.is_empty() {
          Vec::new()
        } else {
          read_processes(&mut system);
          measure(&system, &watched)
        };
        if events
          .send(Event::Sample(Sample { agents, machine }))
          .is_err()
        {
          return;
        }
      }
    });
    Sampler {
      watch,
      sent: Vec::new(),
    }
  }

  /// Tells the thread which agents to measure. Costs nothing when the list
  /// has not changed.
  pub fn watch(&mut self, list: Vec<Watch>) {
    if list != self.sent {
      let _ = self.watch.send(list.clone());
      self.sent = list;
    }
  }
}

/// Threads are left out. On Linux they are listed as processes of their own
/// unless asked not to, and each would count the shared memory again.
fn read_processes(system: &mut System) {
  system.refresh_processes_specifics(
    ProcessesToUpdate::All,
    true,
    ProcessRefreshKind::nothing()
      .with_cpu()
      .with_memory()
      .without_tasks(),
  );
}

/// Adds up each watched process and everything below it.
fn measure(system: &System, watched: &[Watch]) -> Vec<AgentSample> {
  let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
  for (pid, process) in system.processes() {
    if let Some(parent) = process.parent() {
      children.entry(parent).or_default().push(*pid);
    }
  }
  let mut samples = Vec::new();
  for watch in watched {
    let root = Pid::from_u32(watch.pid);
    if system.process(root).is_none() {
      // It ended between the manager's list and this read.
      continue;
    }
    let mut tree = vec![root];
    let mut index = 0;
    while index < tree.len() {
      for child in children.get(&tree[index]).into_iter().flatten() {
        if !tree.contains(child) {
          tree.push(*child);
        }
      }
      index += 1;
    }
    let (mut cpu, mut rss) = (0.0f32, 0u64);
    for process in tree.iter().filter_map(|pid| system.process(*pid)) {
      cpu += process.cpu_usage();
      rss += process.memory();
    }
    samples.push(AgentSample {
      id: watch.id,
      cpu,
      rss,
      children: tree.len() as u32 - 1,
    });
  }
  samples
}
