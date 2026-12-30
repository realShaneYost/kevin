//! M0: the fake agent runs on a real PTY and behaves like a full-screen CLI.

mod common;

use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::time::Duration;

use common::{Term, TestDir, fake_agent_bin};
use kevin::fake::WAITING_MARK;
use rustix::process::Signal;

const SOON: Duration = Duration::from_secs(10);

#[test]
fn runs_a_script_and_writes_findings() {
  let dir = TestDir::new();
  let findings = dir.join("agents/findings/out.md");
  let env = [
    ("KEVIN_AGENT", "m0"),
    ("KEVIN_FINDINGS", findings.to_str().unwrap()),
  ];
  let mut term = Term::start(
    &fake_agent_bin(),
    &["--script", "work:1,finish"],
    &env,
    &dir,
    30,
    100,
  );

  term.wait_for_text("summary: all steps done", SOON);
  let text = term.screen.text();
  assert!(text.contains("working on it, line 2"), "{text}");
  assert!(text.contains("fake-agent · m0 · 100x30"), "{text}");
  assert!(term.screen.vt().alternate_screen());
  assert!(term.screen.bracketed_paste());
  // One real newline per transcript line, which is what the output-rate metric counts.
  assert!(
    term.screen.newlines >= 4,
    "newlines: {}",
    term.screen.newlines
  );

  let written = std::fs::read_to_string(&findings).expect("findings file");
  assert!(
    written.starts_with("Fake agent m0 finished its script."),
    "{written}"
  );
  for heading in ["## What I found", "## What I changed", "## Open questions"] {
    assert!(written.contains(heading), "{written}");
  }

  // The terminal answered the cursor-position question (plan D10).
  term.wait_for_text("cursor reply yes", SOON);

  term.type_text("/exit\r");
  assert_eq!(term.wait_exit(SOON).code(), Some(0));
}

#[test]
fn asks_waits_and_takes_an_answer() {
  let dir = TestDir::new();
  let mut term = Term::start(
    &fake_agent_bin(),
    &["--script", "ask:\"Which one, a or b?\",work:0.4,crash:3"],
    &[],
    &dir,
    24,
    80,
  );
  term.wait_for_text(WAITING_MARK, SOON);
  assert!(term.screen.text().contains("Which one, a or b?"));
  // It really waits.
  std::thread::sleep(Duration::from_millis(300));
  assert!(term.pty.try_wait().is_none());
  term.type_text("the first");
  term.wait_for_text("> the first", SOON);
  term.type_text("\r");
  assert_eq!(term.wait_exit(SOON).code(), Some(3));
}

#[test]
fn takes_a_pasted_task_and_its_script() {
  let dir = TestDir::new();
  let findings = dir.join("f.md");
  let env = [("KEVIN_FINDINGS", findings.to_str().unwrap())];
  let mut term = Term::start(&fake_agent_bin(), &[], &env, &dir, 24, 80);
  term.wait_for_text("no task given", SOON);
  term.type_text("\x1b[200~Tidy the note.\nscript: work:0.2,finish\x1b[201~");
  term.wait_for_text("Tidy the note.⏎script: work:0.2,finish", SOON);
  term.type_text("\r");
  term.wait_for_text("task: Tidy the note.", SOON);
  term.wait_for_text("summary: all steps done", SOON);
  assert!(
    std::fs::read_to_string(&findings)
      .unwrap()
      .contains("- Task: Tidy the note.")
  );
  term.type_text("/exit\r");
  assert_eq!(term.wait_exit(SOON).code(), Some(0));
}

#[test]
fn reads_a_prompt_file_and_reflows_on_resize() {
  let dir = TestDir::new();
  let prompt = dir.join("task.md");
  std::fs::write(
    &prompt,
    "Preamble.\n\nTask:\nCount the files.\nscript: silent:30\n",
  )
  .unwrap();
  let mut term = Term::start(
    &fake_agent_bin(),
    &["--prompt-file", prompt.to_str().unwrap()],
    &[],
    &dir,
    24,
    80,
  );
  term.wait_for_text("task: Count the files.", SOON);
  term.wait_for_text("80x24", SOON);
  term.resize(36, 118);
  term.wait_for_text("reflowed to 118 x 36", SOON);
  term.wait_for_text("118x36", SOON);
  term.type_text("/exit\r");
  assert_eq!(term.wait_exit(SOON).code(), Some(0));
}

#[test]
fn ends_on_sigterm_unless_deaf() {
  let dir = TestDir::new();
  let mut term = Term::start(
    &fake_agent_bin(),
    &["--script", "silent:30"],
    &[],
    &dir,
    24,
    80,
  );
  term.wait_for_text("silent:30", SOON);
  term.pty.signal_group(Signal::TERM);
  assert_eq!(term.wait_exit(SOON).code(), Some(128 + 15));

  let mut term = Term::start(
    &fake_agent_bin(),
    &["--script", "deaf,silent:30"],
    &[],
    &dir,
    24,
    80,
  );
  term.wait_for_text("deaf: ignoring /exit, SIGTERM and SIGHUP", SOON);
  term.pty.signal_group(Signal::TERM);
  term.wait_for_text("deaf: ignoring signal 15", SOON);
  term.type_text("/exit\r");
  term.wait_for_text("deaf: ignoring /exit", SOON);
  assert!(term.pty.try_wait().is_none());
  term.pty.signal_group(Signal::KILL);
  assert_eq!(term.wait_exit(SOON).signal(), Some(9));
}

#[test]
fn a_command_that_cannot_start_says_so() {
  let dir = TestDir::new();
  let mut term = Term::start(Path::new("/nonexistent/agent-cli"), &[], &[], &dir, 24, 80);
  let status = term.wait_exit(SOON);
  let text = term.screen.text();
  if cfg!(target_os = "macos") {
    // Here the network guard is the program that fails to find the command.
    assert_ne!(status.code(), Some(0), "{text}");
  } else {
    assert_eq!(
      status.code(),
      Some(kevin::manager::pty::EXEC_FAILED_CODE),
      "{text}"
    );
    assert!(
      text.contains(kevin::manager::pty::EXEC_FAILED_MARK),
      "{text}"
    );
  }
}

#[test]
fn the_child_is_a_session_leader_with_a_terminal() {
  let dir = TestDir::new();
  let mut term = Term::start(
    Path::new("/bin/sh"),
    &["-c", "echo pid $$; tty; sleep 1"],
    &[],
    &dir,
    24,
    80,
  );
  term.wait_for_text("/dev/", SOON);
  let pid = term.pty.pid();
  // The hidden step replaced itself with the command, so the pid is the same.
  assert!(
    term.screen.text().contains(&format!("pid {pid}")),
    "{}",
    term.screen.text()
  );

  // Session leader: its session id is its own pid.
  let mut system = sysinfo::System::new().expect("process table");
  let me = sysinfo::Pid::from_u32(pid);
  system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[me]), true);
  assert_eq!(
    system
      .process(me)
      .expect("child in the process table")
      .session_id(),
    Some(me)
  );

  // Group leader: a signal to the group named by its pid reaches it.
  term.pty.signal_group(Signal::TERM);
  assert_eq!(term.wait_exit(SOON).signal(), Some(15));
}

/// The export file: written again after each turn, in the format a real
/// agent CLI uses, and readable by the code kevin reads token counts with.
#[test]
fn writes_an_export_file_turn_by_turn() {
  let dir = TestDir::new();
  let export = dir.join("out/export.json");
  let mut term = Term::start(
    &fake_agent_bin(),
    &[
      "--script",
      "work:0.2,ask:Which one?",
      "--export",
      export.to_str().unwrap(),
      "--",
      "Count",
      "things",
    ],
    &[],
    &dir,
    30,
    100,
  );
  let calls = || {
    let bytes = std::fs::read(&export).ok()?;
    Some(kevin::manager::usage::parse(&bytes).ok()?.model_calls)
  };
  term.wait_for_text(WAITING_MARK, SOON);
  assert_eq!(calls(), Some(1), "one call for the work step");
  term.type_text("the left one\r");
  term.wait_for_text("script finished", SOON);
  assert_eq!(calls(), Some(2), "one more for the question");
  term.type_text("and now this\r");
  term.wait_for_text("you: and now this", SOON);
  common::wait_until("a call for the line typed at the prompt", SOON, || {
    calls() == Some(3)
  });

  let text = std::fs::read_to_string(&export).unwrap();
  for want in [
    "\"schema_version\": \"ATIF-v1.7\"",
    "\"model_name\": \"fake-model-1\"",
    "\"committed_acu_cost\": 0.02",
    "\"total_prompt_tokens\": 45000",
    "Count things",
    "the left one",
    "and now this",
  ] {
    assert!(text.contains(want), "{want:?} is missing:\n{text}");
  }
  term.type_text("/exit\r");
  assert_eq!(term.wait_exit(SOON).code(), Some(0));
}
