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

## M2

- The shim answers `initialize` with the protocol version the client asked for, as `tools/hello_mcp.py` does, and with `2024-11-05` when the client names none.
- The shim starts even when the config file cannot be read. Each tool call then returns the reason as an error result, so the main session can tell the user. A shim that refused to start would only show up as "server failed" in the agent CLI.
- Inside an agent (`KEVIN_AGENT` set) the shim lists no tools, and a `tools/call` made anyway gets an error result that says why. It also does not send `hello`, so it is not mistaken for the main session's shim.
- A call to a tool kevin does not have is an error result, not a JSON-RPC error, like every other tool failure (spec 9.4).
- The `result` reply carries the size cap the manager applied, so the "cut at N bytes" note is right even if the shim and the manager read different configs.
- `kevin doctor` runs two live checks with kevin's own program: it starts `kevin --version` on a pseudo-terminal and reads the output, and it starts a tagged test process (`kevin __nap`, which only sleeps) and looks for it in the process table. Both end within a second. These are the two mechanisms that differ most between machines, and the second is what stopping leftover processes depends on.
- `kevin doctor` changes nothing: it does not create the findings directory or kevin's own directory. A manager that is not running is a note, not a failure. The exit code is 1 when a check failed.
- `ping` reports whether a shim has said hello and how many calls came through it. The tests use this, and `doctor` could later.

## M3

- The M3 acceptance test reads the state changes from the log, because `done` lasts only a few milliseconds when auto close is on. It also checks the states it can see while they last.
- A task for the fake agent can carry its script at the end of a line (`Check the notes. script: work:3,finish`), so one can be typed in a shell or in the dashboard's new-agent prompt. The manager itself knows nothing about scripts.
- A leave-alternate-screen sequence that is split over two reads is still recognised. The parser test feeds a recording one byte at a time to prove it.
- Recordings made with `debug.record_pty` are readable only by you (mode 0600), like the task files and the log.
- `task_delivery = "type"` waits `task.type_after_quiet_secs` (default 1 s) after the agent's first output has gone still, then pastes. It does not wait for `quiet_after_secs`, which would be 20 s by default.
- The Telemetry box shows last output and waiting time as numbers now. The rate bars and the CPU and memory line arrive with M5, and the box says so.
- `enter`, the digits and `t` are in the key hints but only show a note until phase 3. A digit already selects the agent with that number.
- The Linux network trace test (`nothing_touches_the_network_while_kevin_runs`) has not been run yet: this machine is a Mac. Its trace reader is tested here on sample strace output, and the test body compiles here. Its first real run is the first `cargo test` in WSL or in CI.
- A manager that cannot find `agent_cmd` says so when it starts, on the dashboard's bottom line (or on stderr when headless), and names the config it runs on. The same hint is added to the error a failed `spawn` returns. The usual cause is a manager started without `--config`, and before this the error only appeared in the other pane.

## M4

- Below 100 x 28 the attached view shows the same "pane too small" line as the dashboard. While it shows, what is typed is not passed to the agent, because the user cannot see where it goes. The detach key still works. Agents are not resized to a pane that small.
- An agent that has ended keeps its last screen at the size it had. A pane of another size cuts it at the right and bottom, or leaves room around it.
- When a finished agent printed something after leaving its full-screen view (an error on the way out, usually), the read-only view shows those lines over the bottom rows, under a rule that says what they are. The dashboard's Last output box already showed them.
- `ui.detach_key` is `ctrl-` and one character: a letter or one of `\ ] ^ _`. `ctrl-m`, `ctrl-i`, `ctrl-j` and `ctrl-h` are refused, because a terminal sends the same bytes for Enter, Tab, a line end and (on some terminals) Backspace. `ctrl-[` is refused because it is Esc.
- D8 as built: the detach key detaches at once. If the very next key on the dashboard is the detach key again, kevin goes back to that agent and types the key itself into it. Any other key in between ends that.
- The bottom strip lists agents in number order, not in the dashboard's order, so a chip does not move while you look at it. Names are shortened, then dropped, when the pane is too narrow for all of them.
- A paste into an agent that has not asked for bracketed paste is typed, with each line end as Enter. That is what a terminal does.
- The cursor in the attached view is the terminal's own cursor, put where the agent has it. Kevin does not copy the cursor shape an agent asks for.
- The mouse is not captured, so selecting text with the terminal's own mouse selection works in every view.
- `t` shows a note until the telemetry view arrives with M5.

## M5

- CPU is in percent of one core, as `top` shows it: two busy cores read 200%. It is the agent's process plus every process below it. A CPU graph's full height is one core, or the highest value when the agent used more.
- "Below it" follows the parent links in the process table. A process that cut itself loose from the agent (its own session, parent gone) is not counted in CPU and memory. Closing still finds and stops it, by its tag.
- In a ten-second bucket the CPU value is the average of its samples and the memory value is the highest. A bucket that was not sampled shows the value before it, not zero.
- "Lines per minute now" is the higher of the bucket in progress and the one before it. The bucket in progress alone would read low until its ten seconds are up.
- The sampler thread reads the process table only while an agent is running. The machine's CPU and memory are read every time, which costs two small reads.
- New config key `status.sample_secs` (default 2): how often CPU and memory are read. The tests use 0.5.
- Every read of the process table leaves threads out. On Linux the library lists each thread as a process of its own unless told not to. A thread carries its process's tag and shares its memory, so the tag counts and the memory sums would have been wrong there. This was found by reading the library's source, not by a test: this Mac lists processes only.
- All charts are bars drawn with eighth-height block characters, in the colours of spec 13.5. The mockup draws CPU as a line and memory as an area. A terminal cell cannot draw either cleanly without a second character set.
- The tokens column and chart are there and say "not available yet", as the spec asks. Under 120 columns the telemetry view drops both to make room.
- The telemetry table has one line per agent, not two as in the mockup, so more agents fit before it scrolls. A finished agent shows its findings file name and its peak memory.
- `w` changes the time the four charts cover. The small graphs in the table always show the last ten minutes, so rows stay comparable.
- The bottom line says "machine", not "wsl": on the Mac it is the Mac, and under WSL the machine kevin can see is the WSL instance.
- The dashboard's Telemetry box is one row taller than in M3, for the line with CPU, memory and tokens. Under about 110 columns that line drops its "t full telemetry" hint, which is also in the key hints.
- The reply to `dump` carries the agent's telemetry numbers. The tests read them there.

## M6

- `kevin dump` prints the agent's screen on stdout and the tuning notes on stderr: the lines the waiting patterns look at, and for each pattern whether it matches. Piping the screen to a file or to `grep` stays clean.
- When the selected agent needs input, the last row of the Last output box says `enter attach and answer`. The mockup has no such hint. It is the one moment where the next key is not obvious.
- Every graph spans its full width and is true to time: the right edge is now, the left edge is the start of the window. An agent younger than the window leaves the left part empty. Before this, a young agent's few values were drawn at the left edge of a mostly empty chart, under a time axis that did not match them.
- The charts in the telemetry view grow with the pane, up to half the height of their box. A fixed twelve rows left most of a tall pane empty.
- The Nord pass was done on pictures rendered from the same cell buffers the tests compare, not in a terminal. The colours of spec 13.5 are in use where it names them. How they look in a real terminal still has to be judged by eye.
- Idle cost, measured on the Mac with two silent agents: the manager used 0.2 seconds of CPU in 20 seconds, about 1% of one core, and 11 MB of memory.
- `q` asks before quitting while any agent process is alive, including the second or so in which a finished agent is being closed.
- README and TUNING.md name the real agent CLI's commands only where the spec gives them (`devin-fed mcp add kevin -- kevin mcp`, the `agent_args` example). Everything about how that CLI behaves is written as a thing to check, because it could not be run here.

## After M6

- 24-bit colour is no longer decided by `COLORTERM` alone. Terminals under WSL take 24-bit colour and rarely set that variable, so kevin fell back to the 256 standard colours there. Those have no blue-grey, and the Nord background came out as a plain grey that reads as brownish next to the blues. Kevin now also goes by Windows Terminal's `WT_SESSION`, by `WSL_DISTRO_NAME`, by a short list of terminal names, and by tmux, which converts by itself where it has to. `ui.truecolor` (`"auto"`, `"always"`, `"never"`) overrides the guess, and `kevin doctor` has a `colours` line that says what was decided and why.
- The numbers next to the output-rate bars carry their unit (`12 lines/min now · peak 40`). In a narrow pane the label goes before the unit does.
- The Agents list is newest first. The agents that wait on the user still come before the rest, and within both groups the newest is on top. Before this the rest were in spawn order, so a long list kept its oldest agents in view and the newest below the fold. The numbers do not change, and the telemetry view's "waiting" order follows the same rule.
- Token counts are read from the agent CLI's export file, the second lead of spec section 14. A sample file from the work machine showed the format: the Agent Trajectory Interchange Format, version 1.7, with `prompt_tokens`, `completion_tokens` and a `committed_acu_cost` on each call of the model. What follows from that:
  - It is off unless `usage.export_args` is set. Turning it on changes the agent's command line and makes the CLI write whole conversations to disk, and neither should happen unasked.
  - The files go to `~/.kevin/usage/`, which only the user can open. A file is removed when its agent has ended, unless `usage.keep_files` is set. A manager that stops removes the files of the agents it takes down.
  - A thread of its own reads the files, so a large file never holds up the main loop. Only the numbers and the model's name are parsed. The conversation's text is skipped by the parser and never reaches kevin's memory as text, the screen or the log.
  - A total is the larger of the steps' sum and the file's own `final_metrics`. The format allows steps to be left out of the list while the totals still cover them.
  - Conversations of subagents that the file embeds are counted in. By the format's wording a conversation's figures cover its own steps only.
  - ACUs are the sum of `committed_acu_cost` over the steps. Whether that field is the cost of one step could not be seen in the sample, whose numbers were blanked out. TUNING.md section 6 has the comparison that settles it.
  - The views tell "not set up" (no export file was asked for) from "not available yet" (the file has not been written). Where the row of facts is too narrow, the facts about the process make room for those about what the agent used.
  - The fake agent takes `--export <file>` and writes a file of the same shape with made-up numbers: one model call per script step, one for every two seconds of work, and one for every line typed at it.
  - The totals of an agent that ends are one line in the log.
- A done agent stays open. `close.auto_close` is now `false` by default, where the spec has `true`. With it on, nothing could be asked of an agent after its findings, and that turned out to be wanted often. What follows from it:
  - `x` on a done agent that was given more work first types `close.wrap_up_input`, a line that asks the agent to bring its findings file up to date. `exit_input` follows when the file has been saved again and has held still for `done_grace_secs`. Without this, the findings would say nothing of the later work, and the main session reads only the findings.
  - "More work" is a line the user submitted into a done agent: while attached, by a paste, or with `kevin send`. An empty line does not count, and neither does one that starts with `/`, which is a command of the CLI's own. Kevin follows the typed line only as far as that needs: its first character and a rough length.
  - The preamble is unchanged. The agent is told about the update when it is asked for, not before.
  - The wait ends after `wrap_up_timeout_secs`. The agent then stays open, marked `findings not updated`, and is not asked a second time. Closing it for good is the user's call, since work may be lost.
  - The line is typed when the agent has come to rest: it is done, its screen has held still for `task.type_after_quiet_secs` (one second), and no waiting pattern matches. A line typed into a turn that is still going on may be queued by the CLI or lost, and which of the two is not known.
  - `x` again during the wait types `exit_input` at once.
  - In the Agents list a done agent whose process has ended reads `closed`, where both read `done` before. With done agents staying open, the list has to say which rows `x` still applies to. The top bar, the telemetry view and the list the main session gets keep counting both as done.
  - A done agent that was given more work can become `needs input`, and is `done` again when its screen moves on. Before, `done` was final while the process lived. Nothing is typed into an agent whose screen matches a waiting pattern: the wrap-up is refused with a message, for the reason of plan D5.
  - Quitting kevin, and a signal, close agents without the update. Waiting for several agents to write files would hold up a shutdown that must not hang. The quit dialog says how many agents this concerns.
  - The fake agent updates its findings when asked, takes more steps at its prompt (`script: …`), and has a `forgetful` step for an agent that does not.
- With token counts on, the dashboard's Telemetry box shows what was used, in place of the output-rate bars: the selected agent's cost with the tokens it was for, and the totals of all agents for the day and the month. The bars stay for a config without token counts, and the telemetry view keeps its charts either way. The reasoning:
  - "Last output" already says whether an agent is alive, which is what the bars were read for. The cost is the figure that decides whether to start another agent.
  - Cost and tokens stand together, the tokens under the cost as what it was for, so that the two can be compared at a glance.
  - Both the selected agent and the total are shown. One agent's cost says what a task took. The total says where the day stands.
  - Columns are placed from the left for as long as they fit. A column with no room goes to the last line as a plain number. The lines under the numbers grow in turn while there is room.
- `kevin.work.toml` is the config the work machine runs with: `devin-fed`, token counts on, done agents left open. `kevin.example.toml` stays the list of every key with its default. The work file leaves out what is found on that machine (`launch_dir`, `waiting_patterns`, `agent_args`), and its first lines say to bring an existing `kevin.toml` up to date from it and not to replace it, because a replaced file loses those.
- The day's and the month's totals are kept in `~/.kevin/spent.jsonl`, one line of numbers for each agent that has ended. The thread that reads the export files writes the line, so that it is also written when the manager stops. The main loop reads the file once, at start, and from then on adds up what the thread reports. Agents that are still running are added in from their latest figures and are not in the file. The totals cover kevin's agents only, and there is no allowance to compare them with: kevin cannot see what the main session uses.
