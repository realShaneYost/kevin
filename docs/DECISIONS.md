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
