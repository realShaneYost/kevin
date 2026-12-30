//! Agents from start to end, through a real headless manager and the fake
//! agent. The checks for processes left behind matter most here.

mod common;

use std::time::Duration;

use common::{Kevin, World, wait_until};
use kevin::ipc::{Op, Request, client};
use kevin::manager::procs::Procs;
use kevin::manager::status::State;
use rustix::process::Signal;

const SOON: Duration = Duration::from_secs(10);

/// M1 "done when": three fake agents reach the right end states.
#[test]
fn three_agents_reach_their_end_states() {
  let mut kevin = Kevin::start();
  let said = kevin.spawn_agent("crasher", "crash:3");
  assert_eq!(
    said.trim(),
    format!(
      "Started agent crasher. It will write its findings to findings/{}-crasher.md. You do not need to wait for it.",
      kevin::paths::today()
    )
  );
  kevin.spawn_agent("leaver", "work:60");
  kevin.spawn_agent("closed", "work:60");

  kevin.wait_state("crasher", State::Exited, SOON);
  let crasher = kevin.agent("crasher");
  assert_eq!(crasher.exit_code, Some(3));
  assert_eq!(crasher.note.as_deref(), Some("exit code 3"));

  kevin.wait_state("leaver", State::Working, SOON);
  kevin.wait_state("closed", State::Working, SOON);
  let numbers: Vec<usize> = kevin.agents().iter().map(|a| a.number).collect();
  assert_eq!(numbers, [1, 2, 3]);

  // Typed into its terminal, as a user would.
  kevin.ok(&["send", "leaver", "/exit\\r"]);
  kevin.wait_state("leaver", State::Exited, SOON);
  assert_eq!(kevin.agent("leaver").exit_code, Some(0));

  let closed_pid = kevin.agent("closed").pid.expect("pid");
  assert_eq!(
    kevin.ok(&["close", "closed"]).trim(),
    "Closing agent closed."
  );
  kevin.wait_state("closed", State::Exited, SOON);
  assert_eq!(kevin.agent("closed").note.as_deref(), Some("closed by you"));
  assert!(
    !Procs::new().unwrap().exists(closed_pid),
    "the closed agent's process is gone"
  );
  kevin.assert_nothing_left(kevin.pid, Duration::from_secs(3));

  let list = kevin.ok(&["list"]);
  assert!(list.contains("crasher  exited (exit code 3)"), "{list}");
  assert!(list.contains("closed  exited (closed by you)"), "{list}");
  assert!(kevin.fails(&["send", "closed", "x"]).contains("has ended"));
  assert_eq!(
    kevin.ok(&["close", "closed"]).trim(),
    "Agent closed has already ended."
  );
  assert!(
    kevin
      .fails(&["close", "nobody"])
      .contains("No agent named nobody. Known agents: crasher, leaver, closed.")
  );

  kevin.signal(Signal::TERM);
  let status = kevin.wait_exit(SOON);
  assert_eq!(status.code(), Some(128 + 15));
  assert!(!kevin.socket.exists(), "the socket file is removed on exit");
}

/// D3: a process the agent moved into its own session is out of reach of a
/// signal to the agent's process group. It is found by its tag.
#[test]
fn a_process_that_left_the_group_is_still_stopped() {
  let kevin = Kevin::start();
  kevin.spawn_agent("builder", "detach:300,work:60");
  kevin.wait_screen("builder", "detached child pid", SOON);
  wait_until("two tagged processes", SOON, || {
    kevin.tagged(kevin.pid).len() == 2
  });
  let tagged = kevin.tagged(kevin.pid);
  let agent_pid = kevin.agent("builder").pid.unwrap();
  let child_pid = *tagged
    .iter()
    .find(|p| **p != agent_pid)
    .expect("the detached child");

  kevin.ok(&["close", "builder"]);
  kevin.wait_state("builder", State::Exited, SOON);
  kevin.assert_nothing_left(kevin.pid, Duration::from_secs(5));
  assert!(
    !Procs::new().unwrap().exists(child_pid),
    "the detached child is gone"
  );
}

/// The detached child outlives an agent that ends by itself, too.
#[test]
fn leftovers_of_an_agent_that_ended_by_itself_are_stopped() {
  let kevin = Kevin::start();
  kevin.spawn_agent("builder", "detach:300,crash:4");
  kevin.wait_state("builder", State::Exited, SOON);
  assert_eq!(kevin.agent("builder").exit_code, Some(4));
  kevin.assert_nothing_left(kevin.pid, Duration::from_secs(5));
}

#[test]
fn an_agent_that_ignores_sigterm_is_killed() {
  let kevin = Kevin::start();
  kevin.spawn_agent("stubborn", "deaf,work:60");
  kevin.wait_screen("stubborn", "deaf:", SOON);
  kevin.ok(&["close", "stubborn"]);
  // SIGTERM is ignored. SIGKILL follows after close.term_timeout_secs.
  std::thread::sleep(Duration::from_millis(400));
  assert_eq!(
    kevin.agent("stubborn").state,
    State::Working,
    "still there after SIGTERM"
  );
  kevin.wait_state("stubborn", State::Exited, SOON);
  assert_eq!(
    kevin.agent("stubborn").exit_code,
    None,
    "ended by a signal, not by exiting"
  );
  kevin.assert_nothing_left(kevin.pid, Duration::from_secs(3));
}

/// D4: closing the terminal pane (SIGHUP) or a plain kill (SIGTERM) takes
/// every agent down, including the awkward ones.
#[test]
fn manager_shutdown_leaves_nothing_behind() {
  for signal in [Signal::TERM, Signal::HUP] {
    let mut kevin = Kevin::start();
    kevin.spawn_agent("plain", "work:60");
    kevin.spawn_agent("builder", "detach:300,work:60");
    kevin.spawn_agent("stubborn", "deaf,work:60");
    kevin.spawn_agent("asking", "ask:Which one?");
    kevin.wait_screen("builder", "detached child pid", SOON);
    kevin.wait_screen("stubborn", "deaf:", SOON);
    kevin.wait_state("asking", State::NeedsInput, SOON);
    wait_until("five tagged processes", SOON, || {
      kevin.tagged(kevin.pid).len() == 5
    });

    kevin.signal(signal);
    let status = kevin.wait_exit(Duration::from_secs(12));
    assert_eq!(status.code(), Some(128 + signal.as_raw()), "{signal:?}");
    kevin.assert_nothing_left(kevin.pid, Duration::from_secs(1));
    assert!(!kevin.socket.exists());
  }
}

/// Spec 6.4: if the manager dies without a chance to clean up, the closing
/// terminals hang the agents up.
#[test]
fn agents_end_when_the_manager_is_killed_outright() {
  let mut kevin = Kevin::start();
  kevin.spawn_agent("one", "work:60");
  kevin.spawn_agent("two", "ask:Which one?");
  kevin.wait_state("one", State::Working, SOON);
  kevin.wait_state("two", State::NeedsInput, SOON);
  assert_eq!(kevin.tagged(kevin.pid).len(), 2);
  kevin.signal(Signal::KILL);
  kevin.wait_exit(SOON);
  kevin.assert_nothing_left(kevin.pid, Duration::from_secs(5));
}

#[test]
fn the_limit_on_running_agents() {
  let kevin = Kevin::start_with(&[("max_agents", "2")]);
  kevin.spawn_agent("a", "work:60");
  kevin.spawn_agent("b", "crash:1");
  kevin.wait_state("b", State::Exited, SOON);
  // Ended agents do not count.
  kevin.spawn_agent("c", "work:60");
  let error = kevin.fails(&["spawn", "one too many"]);
  assert_eq!(
    error.trim(),
    "kevin: Already running 2 agents (the limit). Ask the user before starting more."
  );
  assert_eq!(kevin.agents().len(), 3);
  assert!(kevin.fails(&["spawn", "   "]).contains("task"));
}

#[test]
fn names_are_made_unique_and_valid() {
  let kevin = Kevin::start();
  let today = kevin::paths::today();
  // D11: a findings file of today with that name belongs to an earlier agent.
  std::fs::create_dir_all(kevin.vault.join("findings")).unwrap();
  std::fs::write(
    kevin.vault.join(format!("findings/{today}-taken.md")),
    "earlier\n",
  )
  .unwrap();

  assert!(
    kevin
      .spawn_agent("uart", "work:60")
      .contains("Started agent uart.")
  );
  assert!(
    kevin
      .spawn_agent("uart", "work:60")
      .contains("Started agent uart-2.")
  );
  assert!(
    kevin
      .spawn_agent("UART Timeout!", "work:60")
      .contains("Started agent uart-timeout.")
  );
  assert!(
    kevin
      .spawn_agent("taken", "work:60")
      .contains("Started agent taken-2.")
  );
  let said = kevin.ok(&["spawn", "Trace the UART timeout in the telemetry task"]);
  assert!(
    said.contains("Started agent trace-the-uart-timeout."),
    "{said}"
  );
  // The earlier file is not mistaken for this agent's result.
  std::thread::sleep(Duration::from_millis(800));
  assert_eq!(kevin.agent("taken-2").state, State::Working);

  let env = kevin.screen_of("uart-2");
  assert!(
    env.contains("fake-agent · uart-2"),
    "KEVIN_AGENT reaches the agent:\n{env}"
  );
}

#[test]
fn claims_are_shown_and_a_clash_is_warned_about() {
  let kevin = Kevin::start();
  let first = kevin.ok(&[
    "spawn",
    "--name",
    "a",
    "--claim",
    "notes/uart.md",
    "script: work:60",
  ]);
  assert!(!first.contains("Warning"), "{first}");
  let second = kevin.ok(&[
    "spawn",
    "--name",
    "b",
    "--claim",
    "./notes/uart.md",
    "--claim",
    "notes/other.md",
    "script: work:60",
  ]);
  assert!(
    second.contains("Started agent b."),
    "nothing is blocked in v1"
  );
  assert!(
    second.contains("Warning: notes/uart.md is already claimed by the running agent a."),
    "{second}"
  );
  assert_eq!(kevin.agent("b").claims, ["notes/uart.md", "notes/other.md"]);
}

#[test]
fn only_one_manager_per_socket() {
  let world = World::new(&[]);
  // A socket file nothing listens on is stale, and is replaced.
  drop(std::os::unix::net::UnixListener::bind(&world.socket).unwrap());
  assert!(world.socket.exists());
  let kevin = Kevin::start_in(world);

  let second = kevin.run(&["--headless"]);
  assert_eq!(second.status.code(), Some(1));
  let error = String::from_utf8_lossy(&second.stderr);
  assert!(
    error.contains("another kevin is already running"),
    "{error}"
  );
  assert!(kevin.up(), "the first manager is untouched");
}

#[test]
fn an_agent_command_that_does_not_exist() {
  let kevin = Kevin::start_with(&[("agent_cmd", "\"no-such-agent-cli\"")]);
  let error = kevin.fails(&["spawn", "--name", "ghost", "do something"]);
  // The reason, and which config the manager runs on.
  let config = kevin::paths::display_tilde(&kevin.config);
  assert_eq!(
    error.trim(),
    format!(
      "kevin: Could not start agent ghost: agent_cmd \"no-such-agent-cli\" was not found on PATH. \
       The manager's config file is {config}."
    )
  );
  // C15: the row stays, marked failed.
  let ghost = kevin.agent("ghost");
  assert_eq!(ghost.state, State::Failed);
  assert_eq!(ghost.pid, None);
  let result = kevin.ok(&["result", "ghost"]);
  assert!(
    result.starts_with("Agent ghost could not be started"),
    "{result}"
  );
}

#[test]
fn nothing_is_running_without_a_manager() {
  let world = World::new(&[]);
  for args in [
    &["list"][..],
    &["spawn", "x"],
    &["result", "x"],
    &["close", "x"],
    &["send", "x", "y"],
    &["dump", "x"],
  ] {
    let error = world.fails(args);
    assert_eq!(
      error.trim(),
      "kevin: kevin is not running. Start it by running \"kevin\" in a terminal pane.",
      "{args:?}"
    );
  }
}

/// Plan 3.5 and C9: agents cannot start, close or type into agents.
#[test]
fn requests_from_inside_an_agent_are_refused() {
  let kevin = Kevin::start();
  kevin.spawn_agent("inner", "detach:300,work:60");
  kevin.wait_screen("inner", "detached child pid", SOON);
  wait_until("two tagged processes", SOON, || {
    kevin.tagged(kevin.pid).len() == 2
  });
  let agent_pid = kevin.agent("inner").pid.unwrap();
  let detached = *kevin
    .tagged(kevin.pid)
    .iter()
    .find(|p| **p != agent_pid)
    .unwrap();

  // The agent itself, and a process that left its process tree but kept its tag.
  for pid in [agent_pid, detached] {
    for op in [
      Op::Spawn {
        name: None,
        task: "more agents".into(),
        claims: vec![],
      },
      Op::Send {
        name: "inner".into(),
        text: "x".into(),
      },
      Op::Close {
        name: "inner".into(),
      },
    ] {
      let reply = client::send(
        &kevin.socket,
        &Request {
          op,
          pid: Some(pid),
          via: None,
        },
      )
      .unwrap();
      let error = reply["error"].as_str().unwrap_or_default();
      assert!(
        error.contains("comes from inside the agent inner"),
        "{reply}"
      );
    }
    // Looking is allowed.
    let reply = client::send(
      &kevin.socket,
      &Request {
        op: Op::List,
        pid: Some(pid),
        via: None,
      },
    )
    .unwrap();
    assert_eq!(reply["ok"], true);
  }
  assert_eq!(kevin.agents().len(), 1);

  // The command line refuses by itself when it runs inside an agent.
  let out = kevin
    .command(&["spawn", "x"])
    .env("KEVIN_AGENT", "inner")
    .output()
    .unwrap();
  assert!(!out.status.success());
  assert!(String::from_utf8_lossy(&out.stderr).contains("inside the agent inner"));
}

#[test]
fn dump_and_list_json() {
  let kevin = Kevin::start();
  kevin.spawn_agent("one", "work:60");
  kevin.wait_screen("one", "working on it, line 1", SOON);
  let dump = kevin.ok(&["dump", "one"]);
  assert!(dump.contains("fake-agent · one · 120x40"), "{dump}");
  let json: serde_json::Value = serde_json::from_str(&kevin.ok(&["list", "--json"])).unwrap();
  assert_eq!(json[0]["name"], "one");
  assert_eq!(json[0]["state"], "working");
  assert_eq!(
    json[0]["findings_path"],
    format!("findings/{}-one.md", kevin::paths::today())
  );
}

/// `kevin dump` is the tool for filling in the waiting patterns: it shows
/// the lines the patterns look at and what each pattern makes of them.
#[test]
fn dump_shows_what_the_waiting_patterns_see() {
  let kevin = Kevin::start_with(&[(
    "status.waiting_patterns",
    r"['\? waiting for input', '\(y/n\)']",
  )]);
  kevin.spawn_agent("asker", "ask:Overwrite the note?");
  kevin.wait_state("asker", State::NeedsInput, SOON);
  let out = kevin.run(&["dump", "asker"]);
  assert!(out.status.success());
  let (screen, notes) = (
    String::from_utf8_lossy(&out.stdout),
    String::from_utf8_lossy(&out.stderr),
  );
  // The Screen alone on stdout, so it can be saved to a file.
  assert!(screen.contains("Overwrite the note?"), "{screen}");
  assert!(!screen.contains("---"), "{screen}");
  for want in [
    "--- asker: needs input, screen 120x40 ---",
    "The waiting patterns look at these lines (the last 6 that are not empty):",
    "  | Overwrite the note?",
    "  | ? waiting for input",
    r"  matches   \? waiting for input",
    r"  no match  \(y/n\)",
  ] {
    assert!(notes.contains(want), "{want:?} is missing:\n{notes}");
  }

  // Without patterns it says where to put them.
  let bare = Kevin::start_with(&[("status.waiting_patterns", "[]")]);
  bare.spawn_agent("asker", "ask:Overwrite the note?");
  bare.wait_screen("asker", "? waiting for input", SOON);
  let out = bare.run(&["dump", "asker"]);
  let notes = String::from_utf8_lossy(&out.stderr);
  assert!(
    notes.contains("No waiting patterns are set (status.waiting_patterns in the config)"),
    "{notes}"
  );
  assert!(notes.contains("  | ? waiting for input"), "{notes}");
}

/// M3 "done when": a `work,ask,work,finish` agent, answered with `kevin
/// send`, shows working, needs input, working, done, then closes itself,
/// with no leftover processes.
#[test]
fn working_needs_input_working_done_closed() {
  let kevin = Kevin::start();
  kevin.spawn_agent("uart", "work:1,ask:Which one is intended?,work:1,finish");
  kevin.wait_state("uart", State::Working, SOON);
  let pid = kevin.agent("uart").pid.expect("pid");

  kevin.wait_state("uart", State::NeedsInput, SOON);
  let asking = kevin.ok(&["result", "uart"]);
  assert!(
    asking.starts_with("Agent uart has not finished. State: needs input."),
    "{asking}"
  );
  assert!(asking.contains("Which one is intended?"), "{asking}");
  // It waits for as long as nobody answers.
  std::thread::sleep(Duration::from_millis(700));
  assert_eq!(kevin.agent("uart").state, State::NeedsInput);
  assert!(
    !kevin
      .vault
      .join(format!("findings/{}-uart.md", kevin::paths::today()))
      .exists()
  );

  kevin.ok(&["send", "uart", "the 50 ms one\\r"]);
  kevin.wait_state("uart", State::Working, SOON);
  kevin.wait_state("uart", State::Closed, SOON);

  assert_eq!(
    kevin.transitions("uart"),
    [
      "starting -> working",
      "working -> needs_input",
      "needs_input -> working",
      "working -> done",
      "done -> closed"
    ]
  );
  let uart = kevin.agent("uart");
  assert_eq!(
    uart.exit_code,
    Some(0),
    "it left through the exit input, not a signal"
  );
  assert_eq!(uart.note, None);
  assert!(!Procs::new().unwrap().exists(pid));
  kevin.assert_nothing_left(kevin.pid, Duration::from_secs(2));

  let result = kevin.ok(&["result", "uart"]);
  assert!(
    result.starts_with("Fake agent uart finished its script."),
    "{result}"
  );
  assert!(result.contains("- Task: Test task for uart"), "{result}");
  assert!(kevin.ok(&["list"]).starts_with("uart  done  ran "));
  // The ended agent still shows its last full-screen view.
  let screen = kevin.screen_of("uart");
  assert!(
    screen.contains("> the 50 ms one") && screen.contains("wrote findings to"),
    "{screen}"
  );
}

#[test]
fn with_auto_close_off_a_done_agent_stays_until_it_is_closed() {
  let kevin = Kevin::start_with(&[("close.auto_close", "false")]);
  kevin.spawn_agent("fin", "work:0.2,finish");
  kevin.wait_state("fin", State::Done, SOON);
  let pid = kevin.agent("fin").pid.unwrap();
  std::thread::sleep(Duration::from_millis(600));
  assert_eq!(kevin.agent("fin").state, State::Done);
  assert!(Procs::new().unwrap().exists(pid), "still at its prompt");
  assert!(
    kevin
      .ok(&["result", "fin"])
      .starts_with("Fake agent fin finished its script.")
  );

  kevin.ok(&["close", "fin"]);
  kevin.wait_state("fin", State::Closed, SOON);
  assert_eq!(
    kevin.agent("fin").exit_code,
    Some(0),
    "a done agent is asked to leave, not signalled"
  );
  assert_eq!(
    kevin.transitions("fin"),
    ["starting -> working", "working -> done", "done -> closed"]
  );
}

#[test]
fn a_done_agent_that_does_not_leave_is_terminated() {
  // An exit input the fake agent does not understand.
  let kevin = Kevin::start_with(&[("close.exit_input", "\"please leave\\r\"")]);
  kevin.spawn_agent("stays", "work:0.2,finish");
  kevin.wait_state("stays", State::Done, SOON);
  kevin.wait_state("stays", State::Closed, SOON);
  // 128 + SIGTERM: it was signalled after close.exit_timeout_secs.
  assert_eq!(kevin.agent("stays").exit_code, Some(143));
  assert!(
    kevin
      .log()
      .contains("agent stays: SIGTERM to its process group")
  );
  assert!(
    kevin.screen_of("stays").contains("you: please leave"),
    "{}",
    kevin.screen_of("stays")
  );
  kevin.assert_nothing_left(kevin.pid, Duration::from_secs(2));
}

/// C4: an agent that writes its findings and leaves at once is done, not exited.
#[test]
fn leaving_right_after_the_findings_counts_as_done() {
  let kevin = Kevin::start();
  kevin.spawn_agent("quick", "work:0.2,finish,crash:0");
  kevin.wait_state("quick", State::Closed, SOON);
  assert_eq!(
    kevin.transitions("quick"),
    ["starting -> working", "working -> closed"]
  );
  assert!(
    kevin
      .ok(&["result", "quick"])
      .starts_with("Fake agent quick finished its script.")
  );
}

#[test]
fn quiet_is_silence_and_a_spinner_is_work() {
  let kevin = Kevin::start();
  // quiet_after_secs is 1.5 here.
  kevin.spawn_agent("moody", "work:0.3,silent:2.5,work:0.3,spinner:2.5,crash:0");
  kevin.wait_state("moody", State::Quiet, SOON);
  kevin.wait_state("moody", State::Working, SOON);
  kevin.wait_state("moody", State::Exited, SOON);
  assert_eq!(
    kevin.transitions("moody"),
    [
      "starting -> working",
      "working -> quiet",
      "quiet -> working",
      "working -> exited"
    ],
    "a spinner changes the screen, so it never goes quiet"
  );
}

#[test]
fn the_task_file_holds_the_preamble_and_the_task() {
  let kevin = Kevin::start();
  let today = kevin::paths::today();
  kevin.ok(&[
    "spawn",
    "--name",
    "reader",
    "Read notes/a.md and sum it up.\nscript: work:60",
  ]);
  let path = kevin.home.join(format!("tasks/{today}-reader.md"));
  let text = std::fs::read_to_string(&path).expect("task file");
  assert!(
    text.starts_with("You are a background agent started by kevin."),
    "{text}"
  );
  assert!(
    text.contains(&format!("last step: findings/{today}-reader.md\n")),
    "{text}"
  );
  assert!(
    text.ends_with("Task:\nRead notes/a.md and sum it up.\nscript: work:60\n"),
    "{text}"
  );
  use std::os::unix::fs::PermissionsExt;
  assert_eq!(
    std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
    0o600
  );
  assert_eq!(
    std::fs::metadata(&kevin.socket)
      .unwrap()
      .permissions()
      .mode()
      & 0o777,
    0o600
  );
  // The fake agent got it through --prompt-file and shows the caller's first line.
  kevin.wait_screen("reader", "task: Read notes/a.md and sum it up.", SOON);
}

#[test]
fn a_preamble_from_the_config() {
  let kevin = Kevin::start_with(&[(
    "task.preamble",
    "\"House rules. Findings go to {findings_path}.\\n\\nTask:\\n{task}\"",
  )]);
  kevin.ok(&["spawn", "--name", "ruled", "Do the thing. script: work:60"]);
  let text = std::fs::read_to_string(
    kevin
      .home
      .join(format!("tasks/{}-ruled.md", kevin::paths::today())),
  )
  .unwrap();
  assert_eq!(
    text,
    format!(
      "House rules. Findings go to findings/{}-ruled.md.\n\nTask:\nDo the thing. script: work:60",
      kevin::paths::today()
    )
  );
}

#[test]
fn the_task_can_be_passed_as_an_argument() {
  let kevin = Kevin::start_with(&[("task_delivery", "\"arg\"")]);
  kevin.ok(&[
    "spawn",
    "--name",
    "argued",
    "Check the build flags.\nscript: work:0.2,finish",
  ]);
  kevin.wait_state("argued", State::Closed, SOON);
  assert!(
    kevin
      .ok(&["result", "argued"])
      .contains("- Task: Check the build flags.")
  );
}

/// The fallback that needs no flags: wait for the agent to go still, then
/// paste the task into its terminal and press Enter.
#[test]
fn the_task_can_be_typed_in() {
  let kevin = Kevin::start_with(&[
    ("task_delivery", "\"type\""),
    ("task.type_after_quiet_secs", "0.3"),
  ]);
  kevin.ok(&[
    "spawn",
    "--name",
    "typed",
    "Check the build flags.\nscript: work:0.2,finish",
  ]);
  kevin.wait_state("typed", State::Closed, SOON);
  let screen = kevin.screen_of("typed");
  assert!(
    screen.contains("no task given. type or paste one and press enter"),
    "{screen}"
  );
  let result = kevin.ok(&["result", "typed"]);
  assert!(
    result.contains("- Task: Check the build flags."),
    "the whole pasted text arrived as one task:\n{result}"
  );
  assert!(kevin.log().contains("agent typed: typing the task"));
}

#[test]
fn agent_args_reach_the_agent() {
  // The fake agent refuses options it does not know.
  let kevin = Kevin::start_with(&[("agent_args", "[\"--no-such-option\"]")]);
  kevin.spawn_agent("picky", "work:60");
  kevin.wait_state("picky", State::Exited, SOON);
  assert_eq!(kevin.agent("picky").exit_code, Some(2));

  let findings = kevin.dir.join("elsewhere.md");
  let value = format!("[\"--findings\", {:?}]", findings.to_string_lossy());
  let kevin = Kevin::start_with(&[("agent_args", &value), ("close.auto_close", "false")]);
  kevin.spawn_agent("pointed", "work:0.2,finish,work:60");
  wait_until("the findings file where agent_args put it", SOON, || {
    findings.exists()
  });
  // Kevin watches the path it told the agent, so this one is still working.
  assert_eq!(kevin.agent("pointed").state, State::Working);
}

// ---------------------------------------------------------------------------
// M5: telemetry

/// M5 "done when", first half: a `heavy` agent's CPU and memory rise, and
/// fall back when the heavy part is over.
#[test]
fn a_heavy_agent_shows_in_cpu_and_memory() {
  let kevin = Kevin::start_with(&[("status.sample_secs", "0.5")]);
  kevin.spawn_agent("heavy", "silent:2,heavy:5,silent:60");
  const MB: u64 = 1024 * 1024;

  // Idle first: the agent alone, using next to nothing.
  wait_until("two samples of the idle agent", SOON, || {
    kevin.telemetry_of("heavy")["samples"].as_u64() >= Some(2)
  });
  let idle = kevin.telemetry_of("heavy");
  let idle_rss = idle["rss"].as_u64().expect("a memory figure");
  assert!(idle_rss > 0 && idle_rss < 60 * MB, "{idle}");
  assert!(idle["cpu"].as_f64().expect("a cpu figure") < 50.0, "{idle}");
  assert!(
    idle["rss_start"].as_u64() <= idle["rss_peak"].as_u64(),
    "{idle}"
  );
  assert!(
    idle["tokens"].is_null(),
    "tokens are not available in v1: {idle}"
  );

  // The heavy step starts a child that keeps one core busy and holds 64 MB.
  // Both count towards the agent.
  wait_until("cpu and memory to rise", SOON, || {
    let t = kevin.telemetry_of("heavy");
    t["cpu"].as_f64() > Some(30.0)
      && t["rss"].as_u64() > Some(idle_rss + 50 * MB)
      && t["children"].as_u64() == Some(1)
  });

  // Afterwards both fall back. The peaks stay.
  kevin.wait_screen("heavy", "heavy: child finished", SOON);
  wait_until("cpu and memory to fall back", SOON, || {
    let t = kevin.telemetry_of("heavy");
    t["cpu"].as_f64() < Some(15.0)
      && t["rss"].as_u64() < Some(idle_rss + 20 * MB)
      && t["children"].as_u64() == Some(0)
  });
  let after = kevin.telemetry_of("heavy");
  assert!(after["cpu_peak"].as_f64() > Some(30.0), "{after}");
  assert!(
    after["rss_peak"].as_u64() > Some(idle_rss + 50 * MB),
    "{after}"
  );
  assert_eq!(after["rss_start"].as_u64(), idle["rss_start"].as_u64());

  // Once the agent has ended there is no current figure, only the peaks.
  kevin.ok(&["close", "heavy"]);
  kevin.wait_state("heavy", State::Exited, SOON);
  let ended = kevin.telemetry_of("heavy");
  assert!(ended["cpu"].is_null() && ended["rss"].is_null(), "{ended}");
  assert!(
    ended["rss_peak"].as_u64() > Some(idle_rss + 50 * MB),
    "{ended}"
  );
  let samples = ended["samples"].as_u64();
  std::thread::sleep(Duration::from_millis(1200));
  assert_eq!(
    kevin.telemetry_of("heavy")["samples"].as_u64(),
    samples,
    "no samples after the end"
  );
}

/// M5 "done when", second half: a `silent` agent's last-output timer
/// climbs. And the output rate counts the lines an agent prints.
#[test]
fn a_silent_agent_and_a_talkative_one() {
  let kevin = Kevin::start_with(&[("status.sample_secs", "0.5")]);
  kevin.spawn_agent("silent", "silent:60");
  kevin.spawn_agent("talker", "work:60");

  kevin.wait_screen("silent", "step 1/1 silent:60", SOON);
  wait_until("the silent agent's timer to reach 2 s", SOON, || {
    kevin.agent("silent").last_output_secs >= 2
  });
  let first = kevin.agent("silent").last_output_secs;
  wait_until("the timer to climb", SOON, || {
    kevin.agent("silent").last_output_secs > first
  });
  // It printed its first screen and nothing since.
  let silent = kevin.telemetry_of("silent");
  let lines = silent["lines_total"].as_u64().unwrap();
  std::thread::sleep(Duration::from_millis(600));
  assert_eq!(
    kevin.telemetry_of("silent")["lines_total"].as_u64(),
    Some(lines)
  );

  // The talker prints a line every half second: 120 a minute once a whole
  // ten-second bucket is full, and never zero while it works.
  kevin.wait_screen("talker", "working on it, line 4", SOON);
  let talker = kevin.telemetry_of("talker");
  assert!(talker["lines_total"].as_u64() >= Some(4), "{talker}");
  assert!(talker["rate_now"].as_f64() > Some(0.0), "{talker}");
  assert!(
    talker["rate_peak"].as_f64() >= talker["rate_now"].as_f64(),
    "{talker}"
  );
  assert!(kevin.agent("talker").last_output_secs <= 1);
}

// ---------------------------------------------------------------------------
// Token counts

const EXPORT_ON: (&str, &str) = ("usage.export_args", "['--export', '{file}']");

fn export_file(kevin: &Kevin, name: &str) -> std::path::PathBuf {
  let file = format!("{}-{name}.json", kevin::paths::today());
  kevin.home.join("usage").join(file)
}

/// The agent CLI is asked for its export file. Kevin reads the counts out
/// of it while the agent runs, and removes it when the agent has ended.
#[test]
fn token_counts_come_from_the_export_file() {
  let kevin = Kevin::start_with(&[
    EXPORT_ON,
    ("close.auto_close", "false"),
    ("status.sample_secs", "0.25"),
  ]);
  kevin.spawn_agent("counter", "work:0.2,finish");
  let file = export_file(&kevin, "counter");
  kevin.wait_state("counter", State::Done, SOON);
  let usage = || kevin.telemetry_of("counter")["usage"].clone();
  wait_until("the counts of two model calls", SOON, || {
    usage()["model_calls"] == 2
  });
  let seen = usage();
  assert_eq!(seen["model"], "fake-model-1");
  assert_eq!(seen["effort"], "high");
  assert_eq!(seen["prompt_tokens"], 28_500);
  assert_eq!(seen["completion_tokens"], 800);
  assert_eq!(seen["cached_tokens"], 10_000);
  assert_eq!(seen["acus"], 0.04);
  assert_eq!(seen["tool_calls"], 2);
  let telemetry = kevin.telemetry_of("counter");
  assert_eq!(telemetry["tokens"], 29_300);
  assert_eq!(telemetry["usage_on"], true);
  assert!(
    file.exists(),
    "the export file is there while the agent runs"
  );

  // A follow-up typed into the agent is one more turn.
  kevin.ok(&["send", "counter", "one more thing\\r"]);
  wait_until("the follow-up to be counted", SOON, || {
    usage()["model_calls"] == 3
  });

  kevin.ok(&["close", "counter"]);
  kevin.wait_state("counter", State::Closed, SOON);
  wait_until("the export file to be removed", SOON, || !file.exists());
  // What the agent used stays known, and is in the log.
  assert_eq!(usage()["model_calls"], 3);
  let log = kevin.log();
  assert!(
    log.contains(
      "agent counter used: model fake-model-1, 45000 input tokens (20000 from the cache), \
       1200 output tokens, 0.060 ACUs, 3 model calls, 3 tool calls, effort high"
    ),
    "{log}"
  );
  // The log has the numbers. It has nothing of the conversation.
  assert!(!log.contains("one more thing"), "{log}");
}

#[test]
fn without_export_arguments_there_are_no_token_counts() {
  let kevin = Kevin::start();
  kevin.spawn_agent("plain", "work:0.2,finish");
  kevin.wait_state("plain", State::Closed, SOON);
  let telemetry = kevin.telemetry_of("plain");
  assert_eq!(telemetry["usage_on"], false);
  assert!(telemetry["usage"].is_null(), "{telemetry}");
  assert!(telemetry["tokens"].is_null(), "{telemetry}");
  assert!(!kevin.home.join("usage").exists());
}

#[test]
fn export_files_can_be_kept() {
  let kevin = Kevin::start_with(&[
    EXPORT_ON,
    ("usage.keep_files", "true"),
    ("status.sample_secs", "0.25"),
  ]);
  kevin.spawn_agent("kept", "work:0.2,finish");
  kevin.wait_state("kept", State::Closed, SOON);
  wait_until("the last counts", SOON, || {
    kevin.log().contains("agent kept used:")
  });
  let file = export_file(&kevin, "kept");
  let text = std::fs::read_to_string(&file).expect("the export file is kept");
  assert!(text.contains("ATIF-v1.7"), "{text}");
}

/// A manager that stops takes the export files of its agents with it.
#[test]
fn export_files_are_removed_when_the_manager_stops() {
  let mut kevin = Kevin::start_with(&[EXPORT_ON, ("status.sample_secs", "0.25")]);
  kevin.spawn_agent("busy", "work:0.2,silent:120");
  let file = export_file(&kevin, "busy");
  wait_until("the export file", SOON, || file.exists());
  kevin.signal(Signal::TERM);
  kevin.wait_exit(SOON);
  assert!(!file.exists(), "the export file is removed");
  let log = kevin.log();
  assert!(log.contains("agent busy used: model fake-model-1"), "{log}");
}

/// The export arguments go in front of the task, with the path filled in.
#[test]
fn a_cli_that_does_not_know_the_export_arguments() {
  let kevin = Kevin::start_with(&[("usage.export_args", "['--no-such-export', '{file}']")]);
  kevin.spawn_agent("refused", "work:60");
  kevin.wait_state("refused", State::Exited, SOON);
  assert_eq!(kevin.agent("refused").exit_code, Some(2));
  let telemetry = kevin.telemetry_of("refused");
  assert_eq!(telemetry["usage_on"], true);
  assert!(telemetry["usage"].is_null(), "{telemetry}");
}
