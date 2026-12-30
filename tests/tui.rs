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

/// The detach key, as a terminal sends `ctrl-]`.
const DETACH: &str = "\x1d";

/// M4 "done when": attach to an agent that is asking, type an answer,
/// detach, and the agent carries on. Then the finished agent, read only.
#[test]
fn attaching_answering_and_detaching() {
  let world = World::new(&[]);
  let mut term = start(&world, 45, 160);
  world.ok(&[
    "spawn",
    "--name",
    "asker",
    "script: ask:Which one?,work:2,finish\nTrace the timeout",
  ]);
  world.ok(&["spawn", "--name", "other", "script: work:120"]);
  term.wait_for_text("▲ 1 asker", SOON);
  term.wait_for_text("● 2 other", SOON);

  // By number, from the dashboard.
  term.type_text("1");
  term.wait_for_text("ctrl-] dashboard  │  asker  ▲ needs input", SOON);
  term.wait_for_text("agent 1 of 2", SOON);
  // Between the bars is the agent's own screen, at the size it was given.
  term.wait_for_text("fake-agent · asker · 160x43", SOON);
  // The frame arrives in pieces, so wait for the whole of it.
  term.wait_for("the attached view, and no dashboard", SOON, |screen| {
    let lines = screen.lines();
    lines[0].starts_with(" ctrl-] dashboard")
      && lines[1].contains("fake-agent · asker")
      && lines[44].contains("1 asker ▲")
      && lines[44].contains("2 other ●")
      && lines[44].ends_with("ctrl-] then 1-2 to jump")
      && screen.text().contains("Which one?")
      && !screen.text().contains("Agents (2)")
  });

  // What is typed goes to the agent and shows in its prompt box, with the
  // terminal's cursor behind it.
  term.type_text("the second one");
  term.wait_for("the cursor in the agent's prompt box", SOON, |screen| {
    let (row, col) = screen.vt().cursor_position();
    let line = screen.lines()[row as usize].clone();
    let before: String = line.chars().take(col as usize).collect();
    !screen.vt().hide_cursor() && before.ends_with("the second one")
  });
  term.type_text("\r");
  term.wait_for_text("> the second one", SOON);
  term.wait_for_text("thanks, continuing", SOON);
  // The top bar follows the agent's state.
  term.wait_for_text("asker  ● working", SOON);

  // Detach. The dashboard is back and the agent carries on to its end.
  term.type_text(DETACH);
  term.wait_for_text("Agents (2)", SOON);
  world.wait_state("asker", State::Closed, Duration::from_secs(30));
  term.wait_for_text("✓ 1 asker", SOON);
  let path = world.transitions("asker");
  assert_eq!(
    path,
    [
      "starting -> working",
      "working -> needs_input",
      "needs_input -> working",
      "working -> done",
      "done -> closed"
    ],
  );

  // A finished agent can be looked at, and nothing typed there goes anywhere.
  term.type_text("1");
  term.wait_for_text("finished, read only", SOON);
  term.wait_for_text("read only · ctrl-] then 1-2 to jump", SOON);
  term.wait_for_text("> the second one", SOON);
  assert!(
    term.screen.vt().hide_cursor(),
    "no cursor on a finished agent"
  );
  term.type_text("hello?\r");
  // Straight on to the other agent: detach, then its number.
  term.type_text(DETACH);
  term.wait_for_text("Agents (2)", SOON);
  term.type_text("2");
  term.wait_for_text("ctrl-] dashboard  │  other  ● working", SOON);
  term.wait_for_text("agent 2 of 2", SOON);
  assert!(!world.screen_of("other").contains("hello?"));

  // Kevin's own keys do nothing here. Even q is the agent's.
  term.type_text("q");
  world.wait_screen("other", "> q", SOON);
  term.wait_for_text("> q", SOON);
  term.type_text(DETACH);
  term.wait_for_text("Agents (2)", SOON);
  // Enter attaches to the selected agent, which is still the last one.
  term.type_text("\r");
  term.wait_for_text("ctrl-] dashboard  │  other", SOON);
  term.type_text(DETACH);
  term.wait_for_text("Agents (2)", SOON);
  term.type_text("9");
  term.wait_for_text("There is no agent 9.", SOON);
}

/// Every key goes to the agent as the bytes a terminal sends for it. The
/// fake agent's `keys` step prints what it receives.
#[test]
fn keys_reach_the_agent_byte_for_byte() {
  let world = World::new(&[]);
  let mut term = start(&world, 45, 160);
  world.ok(&["spawn", "--name", "typist", "script: keys:120"]);
  term.wait_for_text("● 1 typist", SOON);
  term.type_text("\r");
  term.wait_for_text("keys: showing every byte received", SOON);

  // What a terminal sends for a key, and so what the agent must get.
  let keys: [(&str, &[u8]); 24] = [
    ("a", b"a"),
    ("é", "é".as_bytes()),
    ("enter", b"\r"),
    ("tab", b"\t"),
    ("shift-tab", b"\x1b[Z"),
    ("backspace", b"\x7f"),
    ("ctrl-c", b"\x03"),
    ("ctrl-d", b"\x04"),
    ("ctrl-j", b"\n"),
    ("ctrl-n", b"\x0e"),
    ("ctrl-p", b"\x10"),
    ("ctrl-space", b"\x00"),
    ("ctrl-\\", b"\x1c"),
    ("ctrl-_", b"\x1f"),
    ("up", b"\x1b[A"),
    ("left", b"\x1b[D"),
    ("ctrl-right", b"\x1b[1;5C"),
    ("shift-up", b"\x1b[1;2A"),
    ("home", b"\x1b[H"),
    ("delete", b"\x1b[3~"),
    ("page up", b"\x1b[5~"),
    ("f1", b"\x1bOP"),
    ("f5", b"\x1b[15~"),
    ("alt-enter", b"\x1b\r"),
  ];
  let hex = |bytes: &[u8]| {
    bytes
      .iter()
      .map(|b| format!("{b:02x}"))
      .collect::<Vec<_>>()
      .join(" ")
  };
  for (name, bytes) in keys {
    term.writer_bytes(bytes);
    let want = format!("keys: {}", hex(bytes));
    term.wait_for(&format!("{name} to arrive as {want}"), SOON, |screen| {
      // The last line the agent printed is this key. No key in the list is
      // the same as the one before it.
      screen
        .lines()
        .iter()
        .rev()
        .find(|l| l.contains("keys: "))
        .is_some_and(|l| l.trim().ends_with(&want))
    });
  }
  // Esc on its own. The terminal library waits a moment to see whether a
  // longer sequence follows.
  term.writer_bytes(b"\x1b");
  term.wait_for("esc to arrive", SOON, |screen| {
    screen
      .lines()
      .iter()
      .rev()
      .find(|l| l.contains("keys: "))
      .is_some_and(|l| l.trim().ends_with("keys: 1b"))
  });

  // A paste arrives as one piece, inside the markers the agent asked for.
  term.writer_bytes(b"\x1b[200~two\nlines\x1b[201~");
  let pasted = format!("keys: {}", hex(b"\x1b[200~two\nlines\x1b[201~"));
  term.wait_for_text(&pasted, SOON);

  // D8: the detach key detaches at once. Pressed again straight away, it
  // goes back and the agent gets the key itself.
  term.type_text(DETACH);
  term.wait_for_text("Agents (1)", SOON);
  assert!(!world.screen_of("typist").contains("keys: 1d"));
  term.type_text(DETACH);
  term.wait_for_text("ctrl-] dashboard  │  typist", SOON);
  term.wait_for_text("keys: 1d", SOON);
  // With another key in between, it is not that.
  term.type_text(DETACH);
  term.wait_for_text("Agents (1)", SOON);
  term.type_text("j");
  term.type_text(DETACH);
  term.type_text("9");
  term.wait_for_text("There is no agent 9.", SOON);
  let screen = world.screen_of("typist");
  assert_eq!(screen.matches("keys: 1d").count(), 1, "{screen}");
}

/// M4 "done when", second half: resizing the pane reflows the agent.
#[test]
fn resizing_while_attached() {
  let world = World::new(&[]);
  let mut term = start(&world, 45, 160);
  world.ok(&["spawn", "--name", "one", "script: work:120"]);
  world.ok(&["spawn", "--name", "two", "script: work:120"]);
  term.wait_for_text("● 2 two", SOON);
  term.type_text("1");
  term.wait_for_text("fake-agent · one · 160x43", SOON);

  term.resize(36, 120);
  // The agent redraws for the new size, and kevin's bars are at the new edges.
  term.wait_for_text("fake-agent · one · 120x34", SOON);
  term.wait_for("the bottom strip on the last row", SOON, |screen| {
    let lines = screen.lines();
    lines.len() == 36 && lines[35].contains("1 one ●") && lines[0].ends_with("agent 1 of 2")
  });
  // The agent that is not on screen follows once the size has held.
  world.wait_screen("two", "120x34", SOON);

  // Too small to show: the one line, and typing goes nowhere.
  term.resize(20, 90);
  term.wait_for_text("kevin: pane too small (90x20)", SOON);
  term.type_text("blind");
  term.resize(45, 160);
  term.wait_for_text("fake-agent · one · 160x43", SOON);
  term.type_text("seen");
  term.wait_for_text("> seen", SOON);
  assert!(!world.screen_of("one").contains("blind"));

  // The agent's prompt is its second row from the bottom, so the cursor is
  // on the pane's third row from the bottom.
  term.wait_for("the cursor to follow", SOON, |screen| {
    screen.vt().cursor_position().0 == 42
  });
}

/// A closed pane while attached: the terminal is put back and nothing is left.
#[test]
fn closing_the_pane_while_attached() {
  let world = World::new(&[]);
  let mut term = start(&world, 30, 110);
  let manager_pid = world.manager_pid();
  world.ok(&["spawn", "--name", "one", "script: work:120"]);
  term.wait_for_text("● 1 one", SOON);
  term.type_text("\r");
  term.wait_for_text("ctrl-] dashboard  │  one", SOON);
  kevin::manager::pty::signal_pid(manager_pid, rustix::process::Signal::HUP);
  term.wait_exit(SOON);
  world.assert_nothing_left(manager_pid, Duration::from_secs(2));
  assert!(
    !term.screen.vt().alternate_screen(),
    "kevin left its full-screen view"
  );
}

/// M5 "done when", as a person sees it: in the telemetry view a `heavy`
/// agent's CPU and memory rise, and a `silent` agent's last-output timer
/// climbs. Then the view's own keys.
#[test]
fn the_telemetry_view() {
  let world = World::new(&[("status.sample_secs", "0.5")]);
  let mut term = start(&world, 45, 160);
  world.ok(&[
    "spawn",
    "--name",
    "heavy",
    "script: silent:1,heavy:6,silent:120",
  ]);
  // The selection settles on the first agent before the second arrives.
  term.wait_for_text("1 heavy", SOON);
  world.ok(&["spawn", "--name", "silent", "script: silent:120"]);
  term.wait_for_text("2 silent", SOON);

  // The dashboard's own Telemetry box, for the selected agent.
  term.wait_for_text("output rate, last 10 min", SOON);
  term.wait_for_text("lines/min now", SOON);
  term.wait_for("cpu and memory figures on the dashboard", SOON, |screen| {
    let text = screen.text();
    text.contains("tokens not set up") && text.contains(" MB · ") && text.contains("cpu ")
  });

  term.type_text("t");
  term.wait_for_text(
    "esc dashboard  │  telemetry  sorted by who is waiting on you",
    SOON,
  );
  term.wait_for_text("All agents (2)", SOON);
  term.wait_for_text("heavy, last 10 min", SOON);
  term.wait_for_text("machine cpu", SOON);
  term.wait_for_text("agent processes", SOON);

  // The row of an agent: its name, then state, last output, waiting, the
  // graphs with their numbers.
  fn row_of(text: &str, name: &str) -> Option<String> {
    let found = text
      .lines()
      .find(|l| l.split_whitespace().nth(2) == Some(name) && l.contains(" ago"));
    found.map(str::to_string)
  }
  fn number_before(row: &str, unit: &str) -> Option<f64> {
    let at = row.find(unit)?;
    row[..at].split_whitespace().last()?.parse().ok()
  }
  // The heavy step: one core busy and 64 MB more, in a child process.
  term.wait_for("the heavy agent's cpu and memory to rise", SOON, |screen| {
    let Some(row) = row_of(&screen.text(), "heavy") else {
      return false;
    };
    number_before(&row, "%") >= Some(30.0) && number_before(&row, " MB") >= Some(60.0)
  });
  term.wait_for_text("cpu, with child processes", SOON);
  // And back down when it is over. The chart keeps the peak.
  term.wait_for(
    "the heavy agent's cpu to fall back",
    Duration::from_secs(20),
    |screen| {
      let text = screen.text();
      let Some(row) = row_of(&text, "heavy") else {
        return false;
      };
      number_before(&row, "%") < Some(15.0)
        && number_before(&row, " MB") < Some(40.0)
        && text
          .lines()
          .any(|l| l.contains("peak") && l.contains("% · avg"))
    },
  );

  // The silent agent's timer climbs.
  let ago = |text: &str| -> Option<u64> {
    let row = row_of(text, "silent")?;
    let clock = row[..row.find(" ago")?]
      .split_whitespace()
      .last()?
      .to_string();
    let (minutes, seconds) = clock.split_once(':')?;
    Some(minutes.parse::<u64>().ok()? * 60 + seconds.parse::<u64>().ok()?)
  };
  term.wait_for("the silent agent's timer", SOON, |screen| {
    ago(&screen.text()) >= Some(3)
  });
  let first = ago(&term.screen.text()).unwrap();
  term.wait_for("the timer to climb", SOON, |screen| {
    ago(&screen.text()) > Some(first)
  });

  // s changes the order, w the time the charts cover.
  term.type_text("s");
  term.wait_for_text("sorted by state", SOON);
  term.type_text("s");
  term.wait_for_text("sorted by name", SOON);
  term.type_text("s");
  term.wait_for_text("sorted by cpu", SOON);
  term.type_text("s");
  term.wait_for_text("sorted by who is waiting on you", SOON);
  term.type_text("w");
  term.wait_for_text("heavy, last hour", SOON);
  term.type_text("w");
  term.wait_for_text("heavy, since start (", SOON);
  // The selection moves, and the charts follow it. The newer agent is the
  // row above.
  term.type_text("k");
  term.wait_for_text("silent, since start (", SOON);
  term.type_text("w");
  term.wait_for_text("silent, last 10 min", SOON);

  // Enter attaches to the highlighted agent. Detach goes to the dashboard.
  term.type_text("\r");
  term.wait_for_text("ctrl-] dashboard  │  silent", SOON);
  term.type_text(DETACH);
  term.wait_for_text("Agents (2)", SOON);
  // And esc leaves the telemetry view.
  term.type_text("t");
  term.wait_for_text("All agents (2)", SOON);
  term.type_text("\x1b");
  term.wait_for_text("Agents (2)", SOON);
}

/// The Agents list: whoever waits on the user comes first, then the newest.
#[test]
fn the_newest_agent_is_on_top() {
  let world = World::new(&[]);
  let mut term = start(&world, 45, 160);
  let above = |text: &str, upper: &str, lower: &str| match (text.find(upper), text.find(lower)) {
    (Some(upper), Some(lower)) => upper < lower,
    _ => false,
  };
  world.ok(&["spawn", "--name", "first", "script: work:120\nA task"]);
  term.wait_for_text("● 1 first", SOON);
  world.ok(&["spawn", "--name", "second", "script: work:120\nA task"]);
  world.ok(&["spawn", "--name", "third", "script: work:120\nA task"]);
  term.wait_for("third, second, first", SOON, |screen| {
    let text = screen.text();
    above(&text, "● 3 third", "● 2 second") && above(&text, "● 2 second", "● 1 first")
  });
  // The selection stayed with the agent it was on, which is now the last row.
  term.type_text("j");
  term.wait_for_text("first   ● working", SOON);
  term.type_text("k");
  term.wait_for_text("second   ● working", SOON);

  // An older agent that starts to wait goes above the newer ones.
  world.ok(&["send", "first", "/exit\\r"]);
  world.ok(&["spawn", "--name", "asker", "script: ask:Which one?\nA task"]);
  world.ok(&["spawn", "--name", "fifth", "script: work:120\nA task"]);
  term.wait_for("asker, then the newest", SOON, |screen| {
    let text = screen.text();
    above(&text, "▲ 4 asker", "● 5 fifth") && above(&text, "● 5 fifth", "● 3 third")
  });
  // An agent that has ended keeps its place by age: the oldest is last.
  term.wait_for("the ended agent at the bottom", SOON, |screen| {
    above(&screen.text(), "● 2 second", "✗ 1 first")
  });

  let manager_pid = world.manager_pid();
  kevin::manager::pty::signal_pid(manager_pid, rustix::process::Signal::HUP);
  term.wait_exit(SOON);
  world.assert_nothing_left(manager_pid, Duration::from_secs(2));
}

/// A done agent stays open. More work typed into it is remarked on, quitting
/// warns about it, and `x` has the agent update its findings before it goes.
#[test]
fn closing_a_done_agent_that_was_given_more_work() {
  let world = World::new(&[("close.auto_close", "false")]);
  let mut term = start(&world, 45, 160);
  world.ok(&["spawn", "--name", "more", "script: work:0.2,finish"]);
  term.wait_for_text("✓ 1 more", SOON);
  term.wait_for_text("more   ✓ done", SOON);

  term.type_text("\r");
  term.wait_for_text("ctrl-] dashboard  │  more", SOON);
  term.type_text("also check the HAL default\r");
  term.wait_for_text("you: also check the HAL default", SOON);
  term.type_text(DETACH);
  term.wait_for_text("Agents (1)", SOON);
  term.wait_for_text("✓ done · more work since its findings", SOON);

  // Quitting would close it without that update, and says so.
  term.type_text("q");
  term.wait_for_text("1 got more work after the findings", SOON);
  term.wait_for_text("Closing them with x does.", SOON);
  term.type_text("n");

  term.type_text("x");
  term.wait_for_text("Asked more to update its findings.", SOON);
  wait_until("the agent to close by itself", SOON, || {
    world.agent("more").state == State::Closed
  });
  let file = format!("findings/{}-more.md", kevin::paths::today());
  let findings = std::fs::read_to_string(world.vault.join(file)).expect("the findings file");
  assert!(
    findings.contains("## After the findings\n- also check the HAL default"),
    "{findings}"
  );
  term.wait_for_text("more   ✓ done ", SOON);
  term.type_text("q");
  assert_eq!(term.wait_exit(SOON).code(), Some(0));
}

/// Token counts from the agent's export file reach the dashboard and the
/// telemetry view, and stay when the agent has gone.
#[test]
fn token_counts_are_shown() {
  let world = World::new(&[
    ("usage.export_args", "['--export', '{file}']"),
    ("status.sample_secs", "0.25"),
  ]);
  let mut term = start(&world, 45, 160);
  world.ok(&[
    "spawn",
    "--name",
    "counter",
    "script: silent:1.5,work:1,finish",
  ]);
  // Nothing to show until the agent's first turn is over.
  term.wait_for_text("not available yet", SOON);
  term.wait_for_text("after its first turn", SOON);
  // Three model calls, then the agent is closed. The counts stay, and are
  // the day's total.
  term.wait_for_text("✓ 1 done", SOON);
  for want in [
    "this agent",
    "0.06 ACUs",
    "for 46.2k tokens · 44% cached",
    "all agents today",
    "for 46.2k tokens · 1 agent",
    "model fake-model-1",
  ] {
    term.wait_for_text(want, SOON);
  }

  term.type_text("t");
  term.wait_for_text("tokens, running total", SOON);
  term.wait_for_text("45.0k in · 1.2k out · 44% cached", SOON);
  // A frame arrives in pieces, so each text is waited for.
  for want in [
    "46.2k",
    "acus",
    "0.06",
    "fake-model-1",
    "effort",
    "model calls",
  ] {
    term.wait_for_text(want, SOON);
  }
  // Esc and a letter in one go would read as alt and that letter.
  term.type_text("\x1b");
  term.wait_for_text("Agents (1)", SOON);
  term.type_text("q");
  assert_eq!(term.wait_exit(SOON).code(), Some(0));
  let export = world
    .home
    .join("usage")
    .join(format!("{}-counter.json", kevin::paths::today()));
  assert!(!export.exists(), "the export file is removed");

  // Started again, kevin still knows what was used today.
  let mut term = start(&world, 45, 160);
  term.wait_for_text("Agents (0)", SOON);
  term.wait_for_text("all agents today", SOON);
  term.wait_for_text("for 46.2k tokens · 1 agent", SOON);
  term.type_text("q");
  assert_eq!(term.wait_exit(SOON).code(), Some(0));
}
