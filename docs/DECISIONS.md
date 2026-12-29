# Decisions

Choices made while building, where the spec was silent. One line each. The larger changes to the spec (D1 to D12, C1 to C16), the crate set and the no-network rule are in `PLAN.md`.

## M0

- What is left in `kevin-spec/` after the move is not part of the program and is not committed.
- The fake agent reads its terminal as raw bytes and parses them itself, instead of using crossterm's key reader. That is what lets the `keys` step show the exact bytes it received.
- The fake agent has one more step than the plan listed: `deaf` makes it ignore `/exit`, `SIGTERM` and `SIGHUP`. It exists to test that the close sequence reaches `SIGKILL`.
- The fake agent accepts `--findings <file>`, and writes `./fake-agent-findings.md` when neither that nor `KEVIN_FINDINGS` is set, so it can be tried by hand.
- The fake agent refuses options it does not know (exit code 2), so a wrong `agent_args` shows up at once.
- `kevin send` turns `\r`, `\n`, `\t`, `\e`, `\\` and `\xHH` in its text into the bytes they name. Without that, Enter cannot be typed from a shell.
- When the hidden `__pty-exec` step cannot start the command it prints `kevin: cannot start <command>: <reason>` and exits with code 127.
- A config file with a key kevin does not know is an error that names the key. A typo should not silently fall back to a default.
- `kevin.dev.toml` in the repo root is the config for trying kevin against the fake agent. It is not picked up automatically.
- On Linux the no-network guard does not wrap every test process. One end-to-end test runs under `strace` instead (`tests/no_network.rs`). Linux cannot be run from the Mac, and an untested wrapper around the whole suite was the bigger risk. On macOS every test process runs inside the sandbox.
- New keys in the config beyond the spec: `status.waiting_after_secs` (D6), `status.tick_secs` (C11), `close.term_timeout_secs`, `task.type_after_quiet_secs`, `debug.record_pty` (C13), `socket`.

## M1

- An ended agent keeps its last full-screen view. A full-screen program leaves the alternate screen when it exits, which restores a terminal that is usually empty. So for an agent that has ended, the Last output box, `kevin dump` and the tail in `kevin result` show the view it had just before leaving, followed by anything it printed afterwards.
- The process end is only acted on once the reader thread has delivered the last output, or 400 ms later if something the agent started still holds the terminal open. Otherwise the last lines an agent printed could be missing when its end state is decided.
- Every state change is written to `~/.kevin/kevin.log` as `agent <name>: <from> -> <to>`. This is the record to use when tuning waiting patterns, and the tests read it to see states that pass quickly.
- The process table is read at most once per tick, and only when an agent is being closed or has just ended. In steady state it is not read at all.
- The Agents list shows each agent's fixed number between the glyph and the name (D7).
- Row times are `m:ss` or `h:mm:ss`, without a leading zero, the same form everywhere.
- A confirmation dialog needs `y`. Enter does not confirm, so a stray Enter cannot close an agent or quit.
- `d` (dismiss) is refused while the agent runs. For an ended agent it first looks for processes left behind, and says so if some are still being stopped.
- The status line shows the number of calls made through the MCP shim since the manager started, not "today" as in the mockup. The manager keeps no state across restarts.
- `kevin list` prints `name  state  times  findings path  task`, two spaces apart. `kevin list --json` prints the socket reply's agent array.
- `kevin result` for an agent that has not finished shows its last 15 non-empty Screen lines.
- `kevin spawn` with an empty task is refused.
- Under 110 columns the key hints use smaller gaps, so that `q quit` stays visible at the minimum width of 100.
- A failed start through `spawn` (the agent program is not found or cannot be run) is checked before the terminal is opened, so the caller gets the reason at once (C15). A program that is found but fails inside `exec` is reported as `failed` when it ends.
- The fake agent waits up to 300 ms for the terminal's answer to its cursor question before it runs its script, as real full-screen programs do.
