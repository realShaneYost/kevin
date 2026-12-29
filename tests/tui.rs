//! The real terminal UI, run in a terminal that the test owns. This is as
//! close as a test gets to a person at the keyboard: kevin draws with
//! crossterm into a PTY, and the test reads the result through the same
//! terminal parser kevin uses for agents.

mod common;

use std::time::Duration;

use common::{Term, World, kevin_bin, wait_until};
use kevin::manager::status::State;

const SOON: Duration = Duration::from_secs(10);

fn start(world: &World, rows: u16, cols: u16) -> Term {
  let env = world.env();
  let mut env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
  env.push(("COLORTERM", "truecolor"));
  let mut term = Term::start(&kevin_bin(), &world.args(&[]), &env, &world.dir, rows, cols);
  term.wait_for_text("No agents yet.", SOON);
  wait_until("the manager to answer", SOON, || world.up());
  term
}

/// M1 "done when": agents started from another terminal appear as rows and
/// reach the right end states. Then the dashboard keys.
#[test]
fn the_dashboard_follows_agents_and_keys() {
  let world = World::new(&[]);
  let mut term = start(&world, 45, 160);
  let manager_pid = world.manager_pid();
  term.wait_for_text("no mcp shim seen yet", SOON);

  world.ok(&["spawn", "--name", "one", "script: work:120\nFirst task"]);
  term.wait_for_text("Agents (1)", SOON);
  term.wait_for_text("● 1 one", SOON);
  term.wait_for_text("working on it, line 2", SOON);
  // Agents get the pane minus the two bars of the attached view.
  assert!(
    world.screen_of("one").contains("160x43"),
    "{}",
    world.screen_of("one")
  );

  world.ok(&[
    "spawn",
    "--name",
    "asker",
    "--claim",
    "notes/uart.md",
    "script: ask:Which one?\nSecond task",
  ]);
  // The one that needs input sorts to the top. The selection stays on "one".
  term.wait_for("asker above one", SOON, |screen| {
    let text = screen.text();
    match (text.find("▲ 2 asker"), text.find("● 1 one")) {
      (Some(asker), Some(one)) => asker < one,
      _ => false,
    }
  });
  term.wait_for_text("▲ 1 needs input", SOON);
  assert!(
    term.screen.text().contains("working on it"),
    "still showing the first agent's output"
  );

  term.type_text("k");
  term.wait_for_text("waiting on you", SOON);
  term.wait_for_text("claims notes/uart.md", SOON);
  term.wait_for_text("? waiting for input", SOON);

  // Attach and telemetry are phase 3. The keys say so.
  term.type_text("\r");
  term.wait_for_text("arrives in phase 3", SOON);

  // Close needs a yes when the agent has not finished.
  term.type_text("x");
  term.wait_for_text("asker has not finished. Close it anyway?", SOON);
  term.type_text("n");
  term.wait_for("the dialog to go", SOON, |s| {
    !s.text().contains("Close it anyway?")
  });
  assert_eq!(world.agent("asker").state, State::NeedsInput);
  term.type_text("x");
  term.wait_for_text("Close it anyway?", SOON);
  term.type_text("y");
  term.wait_for_text("✗ exited · closed by you", SOON);

  // A row can only be dismissed once its agent has ended.
  term.type_text("d");
  term.wait_for_text("Agents (1)", SOON);
  term.type_text("d");
  term.wait_for_text("one is still running. x closes it first.", SOON);

  // A new agent from the dashboard itself.
  term.type_text("n");
  term.wait_for_text("New agent", SOON);
  // One line cannot carry a script, so this runs the fake agent's default
  // one: five seconds of work, then findings.
  term.type_text("Write it up\r");
  term.wait_for_text("Started agent write-it-up.", SOON);
  term.wait_for_text("✓ 1 done", Duration::from_secs(20));
  term.wait_for_text(&format!("{}-write-it-up.md", kevin::paths::today()), SOON);

  // Its findings, in the overlay.
  term.type_text("f");
  term.wait_for_text("Fake agent write-it-up finished its script.", SOON);
  term.wait_for_text("esc close", SOON);
  term.type_text("\x1b");
  term.wait_for("the overlay to go", SOON, |s| {
    !s.text().contains("esc close")
  });

  // A smaller pane drops the Findings box, a tiny one says so.
  term.resize(28, 100);
  term.wait_for("no Findings box", SOON, |s| {
    s.text().contains("Agents (2)") && !s.text().contains("Findings")
  });
  term.resize(20, 90);
  term.wait_for_text("kevin: pane too small (90x20)", SOON);
  term.resize(45, 160);
  term.wait_for_text("Findings", SOON);
  // The other agents follow the new size once it has held.
  world.wait_screen("one", "160x43", SOON);

  // Quit asks, because one agent is still running.
  term.type_text("q");
  term.wait_for_text("1 agent(s) still running. Quitting closes them.", SOON);
  term.type_text("y");
  let status = term.wait_exit(SOON);
  assert_eq!(status.code(), Some(0));
  world.assert_nothing_left(manager_pid, Duration::from_secs(2));
  assert!(!world.socket.exists());
}

#[test]
fn quitting_with_nothing_running_does_not_ask() {
  let world = World::new(&[]);
  let mut term = start(&world, 30, 110);
  term.type_text("q");
  assert_eq!(term.wait_exit(SOON).code(), Some(0));
}

#[test]
fn closing_the_pane_takes_the_agents_down() {
  let world = World::new(&[]);
  let mut term = start(&world, 30, 110);
  let manager_pid = world.manager_pid();
  world.ok(&["spawn", "--name", "one", "script: detach:300,work:120"]);
  world.wait_screen("one", "detached child pid", SOON);
  wait_until("two tagged processes", SOON, || {
    world.tagged(manager_pid).len() == 2
  });
  // What a terminal does when its pane is closed.
  kevin::manager::pty::signal_pid(manager_pid, rustix::process::Signal::HUP);
  term.wait_exit(SOON);
  world.assert_nothing_left(manager_pid, Duration::from_secs(2));
}

#[test]
fn without_a_terminal_it_says_what_to_do() {
  let world = World::new(&[]);
  let out = world.run(&[]);
  assert_eq!(out.status.code(), Some(1));
  let error = String::from_utf8_lossy(&out.stderr);
  assert!(
    error.contains("kevin needs a terminal to draw in"),
    "{error}"
  );
  assert!(!world.socket.exists(), "the socket is not left behind");
}

/// A manager started without its config says so on the dashboard, before
/// anyone tries to spawn from another pane.
#[test]
fn a_missing_agent_command_is_shown_at_startup() {
  let world = World::new(&[("agent_cmd", "\"no-such-agent-cli\"")]);
  let mut term = start(&world, 30, 200);
  term.wait_for_text(
    "Agents cannot start: agent_cmd \"no-such-agent-cli\" was not found on PATH.",
    SOON,
  );
  term.wait_for_text("The manager's config file is", SOON);
  term.type_text("q");
  term.wait_exit(SOON);
}
