# Kevin: phase 1 plan

| | |
|---|---|
| Date | 2026-12-28. Revised the same day after the first review: sections 1 to 4, 7 and 8 now describe the smaller crate set chosen in section 10 |
| Based on | `kevin-spec/DESIGN.md` (draft 0.1), the three mockups, `tools/hello_mcp.py` |
| How the crates were checked | Versions from the crates.io API. APIs by reading the published source of each crate, downloaded from crates.io today. Security checks in 10.7 |
| Compiled so far | No project code. With Rust 1.101.0 on this Mac: the whole dependency set, a small drawing test against the ratatui crates, and a PTY test with `unsafe` forbidden (section 7) |

Section 6 lists where the spec changes. All of it was accepted (10.1). Section 10 holds the dependency decision and the security check. Section 11 holds the no-network rule and how each build is tested for it. Phase 2 starts with the crate set in section 1.

## 1. Crates

This section was rewritten after the review. The first version of the plan came to 157 compiled crates. Section 10 has the reasoning and the security check.

### 1.1 What is pinned

Fifteen direct dependencies. With everything they bring in, a build compiles **81 crates on Linux and 82 on macOS**. The full list with versions is in 10.9. There are no test-only dependencies.

| Need | Crate | In `Cargo.toml` | Locked at | Features |
|---|---|---|---|---|
| Drawing: buffer, layout, styles, terminal | `ratatui-core` | `=0.1.2` | 0.1.2 | `std`, `underline-color` |
| Drawing: boxes, tables, charts, bars | `ratatui-widgets` | `=0.3.2` | 0.3.2 | `std`. No calendar |
| Drawing: output to the terminal | `ratatui-crossterm` | `=0.1.2` | 0.1.2 | default |
| Terminal input, raw mode | `crossterm` | `=0.29.0` | 0.29.0 | `events`, `bracketed-paste`. The version the ratatui crates use, so one copy |
| Terminal parsing | `vt100` | `=0.18.1` | 0.18.1 | default |
| PTY, process groups | `rustix` | `1.1` | 1.1.6 | `process`, `pty`, `termios`, `fs` |
| Incoming signals | `signal-hook` | `0.3` | 0.3.18 | default |
| Process stats | `sysinfo` | `=0.40.5` | 0.40.5 | `system` only. Defaults off |
| Config | `serde`, `toml` | `1.0`, `1.2` | 1.0.230, 1.2.3 | `derive` |
| Socket protocol, MCP | `serde_json` | `1.0.157` | 1.0.157 | Not below 1.0.157 (10.8) |
| Patterns | `regex-lite` | `0.1` | 0.1.9 | |
| Local date and time | `jiff` | `1.1` | 1.1.1 | `std`, `tz-system`, `tzdb-zoneinfo`. Defaults off |
| Text width | `unicode-width` | `0.2` | 0.2.3 | |
| Logging | `log` | `0.4` | 0.4.35 | `std` |

What the spec or the first plan named and Kevin does not use:

| Named before | Now | Why |
|---|---|---|
| `ratatui` (the umbrella crate) | its three parts, named directly | Same code, same maintainers. The umbrella crate also lists optional backends (`termwiz`, `termina`). Cargo records those in `Cargo.lock` and downloads them even though they are switched off. Naming the parts takes `Cargo.lock` from 220 entries to 121 and a macOS build from 179 downloaded crates to 98 |
| `tui-term` | our own painter | D1 |
| `notify` | `stat` on the tick | D2 |
| `rmcp`, `tokio` | a hand-written MCP loop, threads | 10.3 |
| `portable-pty` | about 80 lines on `rustix` | 10.3 |
| `clap`, `anyhow`, `tracing` and its two helpers, `regex` | hand-parsed arguments, plain error types, `log`, `regex-lite` | 10.3 |
| `insta`, `tempfile` | golden files, standard-library temp directories | 10.3 |

Of the 121 entries in `Cargo.lock`, 38 are never compiled on Linux or macOS: Windows-only crates, and optional parts that are off. Cargo downloads 16 of those 38 anyway (colour and date helpers for ratatui features Kevin does not enable). Nothing in them is compiled or run.

The minimum Rust version comes out at **1.95** (April 2026), set by `sysinfo`. Current stable is 1.101.0, and the work machine gets the latest (10.1).

Nothing in this set makes a network connection (10.7). The build itself downloads the crates from crates.io once, which is cargo's normal behaviour. `Cargo.lock` is committed and every build command in the README and in CI uses `--locked` (10.8).

### 1.2 What the current APIs change

**`tui-term` 0.3.4 is tied to `vt100` 0.16.2, two releases behind.** `vt100` 0.17 and 0.18 (October 2026) added `REP`, `HPA`, `HVP`, cursor-style and emoji-width handling, fixed bugs with odd terminal sizes, and changed resize to behave like a real terminal. Those are the kinds of sequence a real full-screen CLI sends. `tui-term` has a `Screen` trait meant for other backends, but its `Cell` trait cannot be implemented for the newer `vt100::Cell` from our crate without `unsafe`. So the choice is the old parser with `tui-term`, or the new parser with our own painter. The plan takes the new parser (D1). `tui-term`'s whole paint loop is about 60 lines and serves as the reference.

**`vt100` 0.18.1.** `Parser::new` and `set_size` take `NonZeroU16`, so sizes are clamped to at least 1 before they reach it. The `Screen` exposes what the attached view needs: `cell()`, `cursor_position()`, `hide_cursor()`, `cursor_style()`, `bracketed_paste()`, `application_cursor()`, `alternate_screen()`. Cells carry bold, dim, italic, underline and inverse. There is no strikethrough or blink. The `Callbacks` trait reports every sequence the parser does not handle, which gives a cheap way to answer terminal queries (D10) and to log what the real CLI sends that we ignore.

**`crossterm` 0.29.0 reports `ctrl-]` as `Ctrl+'5'`.** Its parser maps bytes `0x1C` to `0x1F` to the characters `4` to `7` with the control modifier. So the detach key is not matched on the key event. Each key is first encoded to the bytes it will send, and detach is "these bytes equal `0x1D`". That also makes the configurable `detach_key` work for any control key.

**The PTY is opened through `rustix`, with no `unsafe`.** Built and run on this Mac under `#![forbid(unsafe_code)]`:

- The manager opens the PTY pair (`openpt`, `grantpt`, `unlockpt`, `ptsname`), opens the agent's end of it, and sets the size on that end. On macOS the size can only be set once the agent's end is open.
- The agent is started through a hidden first step, `kevin __pty-exec <command> <arguments>`. That step runs with the PTY as its stdin, stdout and stderr. It makes itself a session leader (`setsid`), takes the PTY as its controlling terminal, and then replaces itself with the agent (`exec`). This does the work of a `pre_exec` hook, which would need `unsafe`.
- So every agent is a session leader and its process id is also its process group id. That is what section 7.5 of the spec relies on. The test showed the two ids equal, a resize arriving while the child ran, and a group kill taking a background child with it.
- The child is an ordinary `std::process::Child`. Reaping is `try_wait()`. Signals to the group go through `rustix::process::kill_process_group`.
- Reads and writes on the PTY are blocking. That fits the reader-thread design. It also means writes need their own thread (section 3).
- The manager finds the agent command before it starts anything (C8), so "command not found" never reaches the hidden step. If `exec` still fails, the step prints the reason on the PTY and exits with a reserved code, and the agent shows as `failed` with that reason.
- The path of the binary that runs the hidden step is a parameter. The manager passes its own path. Tests pass the built `kevin` binary.

**The MCP shim is written by hand**, in the shape of `tools/hello_mcp.py`: one JSON object per line on stdin, one per line on stdout.

- `initialize` is answered with the protocol version the client sent, as `hello_mcp.py` does, plus the server name and the `tools` capability.
- Notifications get no reply. `ping` gets an empty result. `tools/list` returns the three tools. `tools/call` runs one. Any other method gets error `-32601`. A line that is not JSON gets `-32700`.
- The tool descriptions and input schemas are string literals copied from section 9 of the spec. A test compares the `tools/list` reply with the spec text.
- A tool that fails returns a normal result with `isError: true` and the reason as text, which is the error style section 9.4 asks for.
- A client on the newest protocol version may skip `initialize`. The shim does not insist on it.
- What we give up against an SDK: protocol changes are ours to follow. A pinned SDK would not have followed them by itself either.

**`sysinfo` 0.40.5.** `System::new()` now returns a `Result`. A process exposes `parent()`, `session_id()`, `start_time()`, `cpu_usage()`, `memory()` and `environ()`. Refreshing with everything switched off still returns pid, parent and start time, so a walk of the process tree is cheap.

**The ratatui crates.** `ratatui` 0.30 is a thin crate over `ratatui-core`, `ratatui-widgets` and `ratatui-crossterm`. Kevin names the three directly (1.1). What the thin crate adds on top is `init()` and `restore()`. Kevin writes those itself in about 30 lines: raw mode, the alternate screen, bracketed paste, and a panic hook that puts the terminal back. It needs its own version anyway, because of bracketed paste. `TestBackend` implements `Display`, so a snapshot test is a string compared with a golden file. `Sparkline`, `BarChart`, `Chart`, `Gauge` and `Table` cover the telemetry mockup. A small drawing test against the three crates compiled and ran here today.

The layout cache feature is left off, which saves one crate (`critical-section`). Layouts are then recomputed every frame. With about fifteen small layouts a frame that should cost nothing noticeable, and M1 measures it. If it does cost, the cache is one feature flag.

**`regex-lite` 0.1.9** has the same syntax as `regex` for what the status patterns need. `\w`, `\d`, `\s` and case-insensitive matching cover ASCII only, and there are no Unicode classes (`\p{...}`). Patterns such as `\(y/n\)` are unaffected. The README will say so.

**`jiff` 1.1.1** calls its local date-and-time type `ZonedDateTime`. Older releases and most examples online call it `Zoned`. Found by compiling.

**`log` 0.4** gives the `info!` and `debug!` macros. The writer behind them is ours: a file in `~/.kevin/`, one line per record, rotated as in C14.

**`signal-hook` 0.3** hands `SIGTERM`, `SIGHUP` and `SIGINT` to a thread as ordinary values. `crossterm` already depends on it.

## 2. Module layout

The spec's layout (section 17) with these additions. Everything else is as drawn there.

```text
src/
  lib.rs                  # new: the crate is a library plus two thin binaries, so tests/ can reach the internals
  main.rs                 # dispatch, and the hidden __pty-exec step (1.2)
  args.rs                 # new: hand-written argument parsing
  paths.rs                # new: ~/.kevin, tilde expansion, socket path rules
  config.rs
  logfile.rs              # new: the file writer behind the log macros
  cli.rs                  # new: the client side of spawn / list / result / close / send / dump
  doctor.rs               # new
  ipc/
    mod.rs                # request and response types
    server.rs  client.rs
  manager/
    mod.rs                # main loop, Event enum
    registry.rs           # agents, names, claims
    agent.rs              # one agent: state machine, close sequence
    pty.rs                # open the PTY (rustix), start the child, reader thread, writer thread, resize
    screen.rs             # new: the vt100 parser behind one small type, query replies, text for status and dump
    status.rs  telemetry.rs  findings.rs
    procs.rs              # new: process tree walks, shared by telemetry, the close sweep, the recursion guard and doctor
  mcp.rs                  # the JSON-RPC loop on stdio
  tui/
    mod.rs  theme.rs      # mod.rs also sets up and restores the terminal
    keys.rs               # key bindings per view
    encode.rs             # new: key event -> bytes for the agent
    dashboard.rs  attached.rs  telemetry.rs
    widgets/              # screen painter, bars, big number, chips
  bin/fake-agent.rs
tests/
  common/mod.rs           # new: start a headless manager, temp directories, golden-file compare, process checks
  golden/                 # new: the expected screens, as text
  lifecycle.rs  ipc.rs  mcp.rs  status.rs  render.rs
  tui.rs                  # new: the real TUI run inside a PTY (section 7)
```

`TODO(v2)` hooks: hard note locking in `registry.rs` where claims are compared, token accounting in `telemetry.rs` where the `Option<u64>` lives, the detached daemon in `manager/mod.rs` at startup, scroll mode in `tui/attached.rs` where the scrollback offset is fixed at 0.

## 3. The event loop

There is no async runtime. Every participant is an OS thread, and they talk over standard-library channels. The owners and the messages are the same as in the first version of this plan. Threads took the place of tasks.

### 3.1 Who runs where

```mermaid
flowchart LR
  subgraph T["helper threads"]
    IN["input thread<br/>crossterm event::read()"]
    RD["reader thread, one per agent<br/>blocking read on the PTY"]
    WR["writer thread, one per agent<br/>blocking write to the PTY"]
    SM["sampler thread<br/>process table every 2 s"]
    SK["socket threads<br/>accept, read one line, wait for the reply"]
    SG["signal thread<br/>SIGTERM, SIGHUP, SIGINT"]
  end
  ML["main loop, on the main thread<br/>owns the registry, every Screen, all UI state"]
  IN -- "Term(event)" --> ML
  RD -- "bytes, bounded channel per agent" --> ML
  RD -- "PtyReady, PtyEof" --> ML
  ML -- "bytes, channel per agent" --> WR
  ML -- "which pids to watch" --> SM
  SM -- "Procs(sample)" --> ML
  SK -- "Ipc(request, reply slot)" --> ML
  SG -- "Signal" --> ML
```

| Who | Waits on | Hands to the main loop |
|---|---|---|
| Main loop | the event channel, with a timeout that ends at the next tick or the next frame | |
| Input | `crossterm::event::read()` | keys, paste, resize |
| Reader, per agent | `read()` on the PTY, 8 KiB at a time | byte chunks on that agent's bounded channel, and one wake-up event |
| Writer, per agent | its queue | nothing. It only writes |
| Sampler | a 2 s sleep, or a request | CPU, memory and descendants per agent, plus machine totals |
| Socket listener | `accept()` on the Unix socket | nothing itself. It starts one short-lived thread per connection |
| Socket connection | one request line, then the reply | one request with a one-shot channel for the reply |
| Signals | `signal-hook` | a shutdown request |

### 3.2 Channels

- **Event channel** (`std::sync::mpsc`, unbounded): everything except agent bytes. Volume is low: keys, socket requests, wake-ups, samples.
- **Bytes, per agent** (`sync_channel`, bounded at 64 chunks): when it is full the reader thread blocks, the PTY fills, and the agent's own writes block. That is how a real terminal slows a noisy program. A flag per agent keeps wake-ups to one per burst.
- **Input bytes, per agent**: main loop to writer thread. The main loop never does a blocking write, so an agent that has stopped reading cannot freeze the UI.
- **Timers**: there are no timer objects. The main loop waits with `recv_timeout` until the earlier of the next one-second tick and the next frame that is due.

One pass of the main loop: take one event and handle it. Then parse a bounded amount of bytes for each agent that has some (about 128 KiB per agent per pass, the rest stays queued behind the next events). Then draw if something changed and 33 ms have passed since the last frame. Keys and socket requests are therefore never stuck behind an agent's output. When nothing happens, the loop wakes once a second.

A socket connection thread lives for one request. It gives up when no complete line arrives within 5 seconds or the line passes a size limit, so a stuck client cannot pile up threads.

### 3.3 Ownership

The main loop owns everything: the registry (agents in spawn order), each agent's PTY handle, child handle, parser and history, the UI state, the config. There is no `Mutex` around program state. The only shared memory is one atomic flag per agent for the wake-up, and the lock inside the log writer.

Two rules keep process handling free of races:

- **Only the main loop reaps.** It calls `try_wait()` on the tick and when a reader reports end-of-file. A process id that has not been reaped cannot be reused, so every signal the manager sends goes to the right process.
- **A live agent's handle kills on drop.** If the main loop unwinds (a panic, an early error), dropping the registry sends `SIGKILL` to each remaining agent's group. A normal quit runs the polite sequence first, so the drop finds nothing alive.

Everything that depends on time is evaluated on the tick: quiet, the waiting patterns, `done_grace`, the close timeouts, the first quiet period for `type` delivery.

### 3.4 Headless mode and the shim

`kevin --headless` runs the same loop with no terminal and no input thread, at a fixed PTY size. The lifecycle tests use it.

`kevin mcp` is a separate small process with one thread: read a line from stdin, answer it on stdout. Each tool call is one connect to the socket, one line out, one line back. It logs to stderr only, never to stdout.

### 3.5 The recursion guard

Every request carries the process id of the client that sent it. The manager refuses `spawn`, `send` and `close` when that process descends from an agent. The client also refuses them itself when `KEVIN_AGENT` is set (C9).

This guard stops accidents, such as an agent's model calling `spawn_agent`. It is not a security boundary, because a client states its own process id. What limits who can talk to the manager is the file system: the socket is mode 0600 inside a 0700 directory, so only processes running as the same user can connect.

## 4. The attached view

### 4.1 Painting the Screen

A widget of about 100 lines in `tui/widgets/screen.rs`. For each cell of the area between the two bars it reads `screen.cell(row, col)` and writes into the ratatui buffer:

- the cell's text, or a space when it is empty. The second half of a wide character is skipped
- foreground and background. Indexed and RGB colours pass through unchanged. The agent's *default* colours map to the Nord text and background, so the agent area matches the bars around it as in the mockup
- bold, dim, italic, underline, inverse

The cursor is the real terminal cursor, placed with `frame.set_cursor_position` where the agent's cursor is, and hidden when the agent hides it. It blinks and takes the shape the user's terminal gives it. For a finished agent the same widget paints the final Screen and no cursor.

The dashboard's Last output box does not use the widget. It is plain text from the same Screen.

### 4.2 Keys

`crossterm` parses what the user types. `tui/encode.rs` turns each event back into the bytes a terminal would send and queues them for the agent's writer. It is one pure function with a table test:

- printable characters as UTF-8, `ctrl` as the control byte, `alt` as an `ESC` prefix
- Enter, Tab, Backspace, Esc, the arrows, Home, End, Page Up, Page Down, Insert, Delete, F1 to F12, with the xterm modifier forms
- arrows in the application form when the agent has switched that mode on
- a paste is wrapped in the bracketed-paste markers when the agent has asked for them

Detach is checked on the encoded bytes (1.2). No other key is intercepted. Finished agents ignore everything but detach.

Limits of this approach:

- Keys that only exist in the newer keyboard protocols arrive in their older form. `shift-enter` is the one that matters: it reaches the agent as plain Enter. `alt-enter` and `ctrl-j` pass through correctly, so whichever of those the agent CLI accepts for a newline will work.
- The mouse is not forwarded in v1. Kevin does not capture it, so selecting text with the mouse in the terminal keeps working while attached.

If the real CLI turns out to need more, the next step is to mirror the agent's keyboard mode onto the outer terminal. That is a v2 item and it does not change the structure.

### 4.3 Resize

The input thread delivers the new size. The agent area is the pane minus the two bars. The attached agent gets `TIOCSWINSZ` and a parser resize in the same pass. The others are resized once the size has held still for half a second, so dragging a pane edge does not send a burst of signals to every agent. Below 100 x 28 nothing is resized and the "pane too small" line shows.

### 4.4 Fallbacks

- If our painter turns out worse than `tui-term`: switch to `tui-term =0.3.4` with `vt100 =0.16.2`. That is a dependency line and deleting one file. The cost is the older parser, and one more crate to check as in 10.7.
- If `vt100` itself draws the real CLI wrongly (spec question 21.7): the parser sits behind one type in `manager/screen.rs`, so a fuller emulator crate can replace it without touching the rest. The byte recording in C13 is how we would find out.

## 5. The fake agent

It is the only test target, so it gets more than the spec's table. It uses `crossterm` for raw mode, the alternate screen and input, which makes it emit the same kind of sequences a real Rust TUI does.

- **Layout**: a status line (its name, the terminal size it sees, the current step), a transcript area, a prompt box with the cursor in it.
- **Transcript**: a scroll region written with real newlines. So the spec's output-rate metric sees lines, and the parser's scroll-region code is exercised.
- **Input**: typed characters show in the prompt box. Enter submits. `/exit` leaves. A bracketed paste is taken as one piece of text. With no prompt given (the `type` delivery mode) the first submitted text is the task.
- **Size**: it redraws on resize and prints the size, so a test can read "reflowed to 118 x 36" off the Screen.
- **Script source**: `--script`, or a line `script: work:3,ask:Which one?,finish` anywhere in the task. That is how `kevin spawn` and the MCP tool give each fake agent its own script without the manager ever reading the task.
- **Steps from the spec**: `work`, `ask`, `finish`, `crash`, `heavy`, `spinner`, `silent`.
- **Added steps**:
  - `keys:<secs>` prints the hex of every byte it receives, so key passthrough is tested byte for byte
  - `paint` draws a card of colours, attributes and wide characters for the painter tests
  - `detach:<secs>` starts a child in its own session, which is the case D4 is about
  - at start it asks the terminal for the cursor position and shows whether an answer came (D10)

## 6. Where the spec needs a change

### 6.1 Decisions

Each has a proposal. All twelve were accepted as proposed (10.1).

| # | Spec | Problem | Proposed |
|---|---|---|---|
| D1 | 16, `tui-term` | It forces the `vt100` release from mid-2025 (1.2) | Paint the Screen ourselves on `vt100` 0.18.1 (4.1). Fallback in 4.4 |
| D2 | 16, `notify` | Done detection needs a timer anyway, because a file must be unmodified for `done_grace`. A watcher adds a second, platform-specific path to the same answer. Under WSL2, inotify also misses changes made from the Windows side on `/mnt/...` paths | Drop `notify`. On each tick, `stat` the findings path of each live agent and the findings directory. About 15 `stat` calls a second with 8 agents. A watcher can be added later behind `findings.rs` |
| D3 | 7.5, "child processes are in its process group and go down with it" | Not always true. Agent CLIs often start shell commands in their own session, so they can stop the whole command later. `SIGKILL` on the agent's group then leaves that build or test run alive. This is the orphan case that matters most | Every agent also gets `KEVIN_AGENT_ID` in its environment, which all its descendants inherit. After the group is signalled, the manager scans for processes still carrying that id and stops them too. Two limits: a long-lived helper an agent started (a build daemon) is stopped with it, and a process that wipes its own environment is only caught if it stayed in the group |
| D4 | 6.4, only `q` and a crash are covered | Closing the terminal pane sends the manager `SIGHUP`, and it dies at once. Agents then get a hangup from the PTY, and anything outside the group survives | On `SIGHUP` and `SIGTERM` the manager runs the close sequence for all agents with short timeouts (2 s, then `SIGTERM`, 2 s, then `SIGKILL`) before it exits. A second `q` during a normal quit skips the waiting |
| D5 | 7.5, manual close sends `exit_input` | Typing `/exit` and Enter into an agent that is asking a question or a permission prompt can be taken as the answer | `exit_input` is only sent when the agent is done and idle at its prompt. A manual close of an agent that is not done goes straight to `SIGTERM`, after the confirmation |
| D6 | 8, waiting is only tested "when quiet" | With `quiet_after_secs = 20`, a question takes 20 s to turn yellow | Add `waiting_after_secs = 3`. The patterns are tested once the Screen has been unchanged that long, so `working` can go straight to `needs_input`. `quiet` still needs 20 s. "Waiting on you" counts from the last Screen change, which is what the mockup shows (both read 3:10) |
| D7 | 13.1 says agents that need input sort to the top. The dashboard mockup lists the waiting agent second, and the attached mockup numbers it 2. So the pictures show spawn order | If digits follow a sorted list, `ctrl-]` then `3` can land on a different agent a second later | Numbers are fixed by spawn order and shown on each row. The list sorts waiting agents to the top as the text says. The selection follows the agent, not the row |
| D8 | 13.2, `ctrl-]` detaches, `ctrl-]` twice sends a literal one | The first press cannot both detach at once and wait to see if a second is coming | The first press detaches at once. A `ctrl-]` on the dashboard straight after goes back to that agent and sends it the literal byte. No timeout, and `ctrl-]` then a digit works as described |
| D9 | 13.1 bottom line, "mcp server up 6h 42m" | The manager cannot see the shim. It only sees socket requests | The shim sends `hello` when the client initialises it and `bye` when its stdin closes, and marks its requests `via: mcp`. The line shows time since the last `hello`, and "no shim seen yet" before one. If a shim is killed without a `bye`, the line is stale until the next `hello` |
| D10 | 6.2, the Screen is passive | Full-screen CLIs ask the terminal questions, most often "where is the cursor". With no answer they wait for a timeout or fail at start | The manager answers three: cursor position, device status, device attributes. Every other unhandled sequence is logged at debug level, which gives us the list of what the real CLI asks for |
| D11 | 9.1 and 7.5, findings file names | Run "uart-timeout" twice on one day and the second agent is `done` at once, because the first one's file is already there | A name also clashes with an existing findings file of today's date, so the second becomes `uart-timeout-2`. And a findings file only counts when it was modified after the agent started |
| D12 | 14, output rate is newlines in the byte stream | A full-screen CLI moves the cursor instead of printing newlines, and one that redraws its lower lines in place prints many. Either way the number may not mean "lines of output" for the real CLI | Build it as specified. The fake agent prints real newlines, so it is tested. Check on the work machine and, if it reads flat or noisy, switch the source to "Screen rows changed per second". That is a change inside `telemetry.rs` only |

### 6.2 Smaller points

Where the spec is silent or loose. These are applied, and each is logged in `docs/DECISIONS.md`.

| # | Point | What is done |
|---|---|---|
| C1 | Tests in `tests/` cannot reach a binary's internals | Add `src/lib.rs` |
| C2 | `dump`, `doctor` and D9 need socket operations the spec does not list | Add `ping`, `dump`, `hello`, `bye` |
| C3 | Tests must not touch the real `~/.kevin` | `KEVIN_HOME` overrides it. `--headless` as in 3.4 |
| C4 | The process ends by itself after writing findings but before `done_grace` | `closed` (shown as done), not `exited` |
| C5 | A name that breaks `[a-z0-9-]{1,32}`, or no name | Clean it up (lowercase, hyphens, cut to 32) instead of refusing. With no name, use the first few words of the task. The reply always states the final name |
| C6 | "Resize the others lazily" | After the size has held for 500 ms, or on attach, whichever is first |
| C7 | `type` delivery when the agent has not switched bracketed paste on | Send the task as typed text with newlines turned into spaces, so it is not submitted line by line |
| C8 | Defaults for `launch_dir` and finding `agent_cmd` | `launch_dir` defaults to the directory the manager was started in. `agent_cmd` is looked up on `PATH`, then next to the `kevin` binary, so `agent_cmd = "fake-agent"` works straight from `target/` |
| C9 | The recursion guard only names `spawn` | Inside an agent (`KEVIN_AGENT` set, or the calling process descends from an agent, see 3.5) `send` and `close` are refused too. `list` and `result` stay allowed for the CLI |
| C10 | The mockup draws "3:10 ago" in a larger font | A terminal has one font size. Large numbers are bold, bright, and on a row of their own |
| C11 | Durations in tests | Config durations accept fractions. The tick length is a config key (default 1 s) so lifecycle tests run in seconds, not minutes |
| C12 | `ctrl-c` on the dashboard | Same as `q`. In raw mode it is only a key, and people press it to quit |
| C13 | "Raw byte logs" in 21.7 | `[debug] record_pty = true` writes each agent's raw output to `~/.kevin/pty/`. Off by default. It also produces the fixtures for the parser tests |
| C14 | `~/.kevin/kevin.log` grows without limit | At startup, a log over 5 MB is renamed to `kevin.log.1` |
| C15 | The process fails to start (`failed`) through the MCP tool | The tool returns an error result with the reason, and the row stays in the list as failed |
| C16 | The state diagram reaches `closed` only from `done`. What is an agent the user closed before it wrote findings? | `exited`, as the diagram implies, with "closed by you" in the Task box. `closed` always means findings exist |

## 7. What can and cannot be run on the Mac

**Rust 1.101.0 is installed on this Mac** (rustup, with cargo, rustfmt and clippy). No project code exists yet. What has been compiled and run so far:

- the whole dependency set of section 1, from the locked versions in 10.9
- a drawing test against the three ratatui crates: a box, a sparkline and a table drawn into a `TestBackend` and printed
- the PTY approach of 1.2 with `#![forbid(unsafe_code)]`: a child on a real terminal at the requested size, a resize, a group kill
- a program that uses all fifteen dependencies the way Kevin will, run inside a sandbox that kills it at the first network attempt (11.3)

The statements about the `vt100` callbacks still come from reading source. The first thing M0 does is compile a small program against them.

**Checked on this Mac**: a pseudo-terminal can be opened and a child run on it, a Unix socket can be bound and connected, and `setsid` plus a group kill works. So the PTY and socket tests will be real runs.

**What can be run**

| Check | Real? | How |
|---|---|---|
| Unit tests: state machine, key encoder, names, config, parser | Yes | `cargo test` |
| Lifecycle: headless manager, fake agents on real PTYs, states over time | Yes | `tests/lifecycle.rs` |
| No leftover processes after close and after manager shutdown | Yes | The test lists every process under the manager before closing and checks each one is gone afterwards. The `detach` step covers D3 |
| MCP handshake and the three tools | Yes | `tests/mcp.rs` sends the same JSON lines as `hello_mcp.py` |
| The three views at 160x45 and 100x28 | Yes, as text | A `TestBackend` printed and compared with golden files, plus direct checks of a few cell colours |
| Attach, type, detach, resize in the real TUI | Yes, mechanically | A test run has no terminal of its own. `tests/tui.rs` runs `kevin` inside a PTY that the test owns, reads its output through `vt100`, sends keys and resizes. It checks what is on the screen and what bytes the fake agent received |
| `fmt`, `clippy -D warnings` | Yes | |

**Not checkable by a test, so these are tried by hand**

- How it looks in a real terminal: Nord colours, glyph widths in the font in use, flicker, the cursor, how typing feels while attached.
- Linux and WSL2. This machine is macOS. The CI file is written, but it only runs after a push. The first Linux run is `cargo test --locked` in WSL, by hand.
- Everything about `devin-fed`: all of the spec's section 21.

## 8. Acceptance per milestone

| | Run as a test | To try by hand |
|---|---|---|
| M0 | `fake-agent --script work:2,finish` inside a PTY from a test, check the Screen and the findings file. Then `fmt`, `clippy`, `test`, all with `--locked`. Then `tools/dep_check.py` against the new `Cargo.lock`, which must show the 83 of 10.9 and nothing else | Run the same command in a real terminal |
| M1 | Lifecycle test with three fake agents: one crashes (`exited`, code 3), one is sent `/exit` through `kevin send` (`exited`, code 0), one is stopped with `kevin close` (`exited`, and no process left). `done` needs the findings watcher, so it arrives with M3. Dashboard snapshot with the Agents list | Start the manager, spawn three from another pane, watch the rows |
| M2 | `tests/mcp.rs`: handshake, list, each tool, manager not running, `KEVIN_AGENT` set (no tools). `kevin doctor` against a temp config | `kevin doctor` on the real config |
| M3 | Lifecycle test of `work,ask,work,finish`, answered through `send`: working, needs input, working, done, closed. Then the process check. Snapshots of the Task, Findings and Last output boxes | The same in two panes with `kevin send` |
| M4 | `tests/tui.rs`: attach to an agent in `ask`, type, detach, agent continues. Resize and read the new size off the fake agent's Screen. `keys` step for byte-exact passthrough. Read-only attach | Attach, type, detach, drag the pane edge |
| M5 | Lifecycle test: a `heavy` agent's CPU and memory samples rise, a `silent` agent's last-output timer climbs. Telemetry snapshots | Watch both in the telemetry view |
| M6 | A fresh `git clone` into a temp directory, `cargo build --release --locked` there, then the README's quick start commands as written | Read the README cold |

The no-network guard of 11.4 is built in M0, with `fake-agent` as its first subject. From M1 on, every test that starts a Kevin process starts it inside that guard.

After each milestone: a commit, a tag, and a few lines on what works, what was run, and what did not go to plan.

Phase 1 changed nothing in this folder except adding this file. `git init`, moving the spec files into `docs/` and `tools/`, the `LICENSE` and the first commit all happen in M0.

## 9. Questions before the build

All five were answered on 2026-12-28. The answers are in 10.1. The table is kept for the record.

| # | Question | Why |
|---|---|---|
| Q1 | Rust is not installed on this Mac. How should it be installed? The standard route is `rustup`, which puts everything in `~/.rustup` and `~/.cargo` and can be removed with `rustup self uninstall` | Phase 2 cannot start without it |
| Q2 | What does `rustc --version` print on the work machine? | 1.95 or newer: the pins in section 1 stand. 1.88 to 1.94: `sysinfo` 0.38.4 is used instead. Older: the work machine needs a `rustup update` |
| Q3 | Can the work machine download from crates.io? | If not, `cargo vendor` is set up so the repo carries its dependencies |
| Q4 | Should any of D1 to D12 or C1 to C16 change? | Otherwise they stand as proposed |
| Q5 | Should the tests also run in a Linux container on the Mac? | Otherwise Linux is first tested in WSL and by CI after a push |

## 10. After the first review (2026-12-28)

### 10.1 Answers

- Q1: Rust 1.101.0 is now installed on this Mac with `rustup` (cargo, rustfmt, clippy).
- Q2: the work machine will get the latest Rust, so the minimum of 1.95 stands.
- Q4: D1 to D12 and C1 to C16 are accepted as proposed.
- Q5: no container run. Kevin never runs in a container. The first Linux run is in WSL.
- Q3 turned into a wider concern: the number of third-party crates. The rest of this section is about that. The decision is in 10.6 and the security check in 10.7.

### 10.2 What the plan as written costs

Measured with `cargo tree` for a Linux build, counting every crate that gets compiled into the release binary:

| Set | Crates compiled | What changes |
|---|---|---|
| Plan as first written | **157** | |
| Step 1 | **93** | Drop `rmcp`, `tokio`, `clap`, `tracing`, `tracing-appender`, `tracing-subscriber`, `anyhow`. Use `regex-lite` in place of `regex`. No test-only crates |
| Step 2 | **83** | Also drop `portable-pty` |
| **Chosen** (10.6) | **81** | Step 2, with ratatui named by its three parts and its layout cache off |
| Step 3 | **44** | Also drop `ratatui` |
| Step 4 | 38 | Also drop `toml`. Not recommended |

Where the 157 came from: `rmcp` alone accounts for 26 crates nobody else needs, `ratatui` for 24 to 38 depending on what else is present, `clap` for 11, the three `tracing` crates for at least 9, `portable-pty` for 9.

### 10.3 What each step means

**Step 1: plain code in place of five frameworks.** No loss of function.

- *MCP shim*: a hand-written JSON-RPC loop of about 200 lines, the same shape as `hello_mcp.py`, which is already proven against `devin-fed`. The cost is that we follow protocol changes ourselves. A pinned SDK would not have updated itself either.
- *No async runtime*: `tokio` was only there because `rmcp` needs it. The main loop becomes a blocking loop on a standard channel with a timeout for the tick and the frame. The socket is a thread on the standard library's `UnixListener`. Signals come through `signal-hook`, which `crossterm` already brings. Section 3 keeps its shape: the same owners, the same messages, threads in place of tasks.
- *Recursion guard*: the client sends its own process id and the manager checks whether it descends from an agent. This replaces the socket peer check, which needed `tokio`.
- *Arguments*: hand-parsed. Nine subcommands and a handful of flags.
- *Logging*: the `log` crate (one crate, from the Rust project) with a small file writer of our own.
- *Tests*: golden files compared by a small helper in place of `insta`. Temp directories from the standard library in place of `tempfile`.

**Step 2: open the PTY ourselves.** About 80 lines on `rustix`, which is already in the tree. No `unsafe`: the child is started through a small `kevin __pty-exec` step that becomes session leader, takes the PTY as its terminal and then replaces itself with the agent. This was built and run on this Mac with `#![forbid(unsafe_code)]`: the child gets a real terminal at the requested size, resize works, the process id equals the group id, and a group kill takes the background child with it. It also removes two `portable-pty` quirks from section 1.2.

**Step 3: draw the screen ourselves.** A cell buffer, a diff that writes only what changed, boxes, text with cutting and wrapping, rows, a table, bars and a line chart drawn with block and braille characters. Roughly 1,000 to 1,300 lines of our own code in place of `ratatui` and the 38 or so crates that only it needs. The attached view barely used `ratatui` in any case. The cost is more code to write and test, and more to check by eye: any drawing glitch is ours to fix. `tests/tui.rs` reads our output back through a real terminal parser, which is a good net for this.

**Step 4: JSON config in place of TOML.** Saves 6 crates and costs comments and readability in the config file. Not worth it.

### 10.4 What is left at 44

| Maintainer | Crates |
|---|---|
| The Rust project (`rust-lang`) | `libc`, `log`, `cfg-if`, `regex-lite` |
| David Tolnay and `serde-rs` | `serde`, `serde_core`, `serde_derive`, `serde_json`, `syn`, `quote`, `proc-macro2`, `unicode-ident`, `itoa`, `zmij` |
| `toml-rs` (Ed Page) | `toml`, `toml_datetime`, `toml_parser`, `toml_writer`, `serde_spanned`, `winnow` |
| Andrew Gallant (author of ripgrep) | `jiff`, `jiff-core`, `memchr` |
| Bytecode Alliance (Dan Gohman) | `rustix`, `linux-raw-sys`, `errno` |
| Amanieu d'Antras | `parking_lot`, `parking_lot_core`, `lock_api`, `scopeguard` |
| `crossterm-rs`, `tokio-rs`, `vorner` | `crossterm`, `mio`, `signal-hook`, `signal-hook-registry`, `signal-hook-mio` |
| Alacritty project, Jesse Luehrs | `vte`, `vt100` |
| Others | `bitflags`, `smallvec`, `arrayvec`, `unicode-width`, `sysinfo`, `document-features`, `litrs` |

Every crate here has more than 100 million downloads except `vt100` (30 million). `vt100` and its parser `vte` are the terminal emulation, the one part that is truly needed and not sensible to write by hand.

Seven of the 44 only run at build time (`syn`, `quote`, `proc-macro2`, `unicode-ident`, `serde_derive`, `document-features`, `litrs`) and are not in the binary.

### 10.5 Getting them onto the work machine

`Cargo.lock` holds a checksum for every crate, and cargo refuses a download that does not match. A published version on crates.io cannot be changed afterwards. So the work machine builds exactly the bytes built and tested here.

Vendoring (committing all dependency source into the repo) would remove the download, but it comes to 320 MB even for the 44-crate set, because cargo also vendors Windows-only crates that never get compiled. Not recommended unless crates.io turns out to be blocked at work.

### 10.6 Decision

Steps 1 and 2 are taken and `ratatui` stays. That was decided on 2026-12-28, subject to the security check in 10.7, which came out clean.

Two trims were found while checking, and both are applied:

- Kevin names ratatui's three parts directly and skips the umbrella crate (1.1). The code that gets compiled is the same.
- ratatui's layout cache is left off (1.2).

The result is **81 crates compiled on Linux and 82 on macOS**. Across the two platforms that is 83 crate versions (10.9). Sections 1 to 4, 7 and 8 above are revised to match.

### 10.7 Security check of the chosen set

Run on 2026-12-28 against the exact 83 versions in 10.9.

| Check | Result |
|---|---|
| Known vulnerabilities in these exact versions. Source: the OSV database, which includes the RustSec and GitHub advisories | **None in any of the 83.** The query was first proven on two old crate versions with known advisories, and it reported them |
| The RustSec advisory database, by crate name, including its "unsound" and "unmaintained" notices | 16 past advisories across 7 of the crates (`hashbrown`, `lock_api`, `lru`, `mio`, `rustix`, `serde_json`, `smallvec`). Every one is fixed in a version at or below ours. No open notice of any kind |
| Versions withdrawn by their authors ("yanked") | None |
| Age of each release | The newest is 17 days old (`mio`, 2026-12-11). See 10.8 |
| Code that runs on the build machine at build time: 12 build scripts and 9 macro crates | Searched for process, file and network use, and the matching lines read. The build scripts run `rustc` to find its version, read cargo's own environment variables, and write only into cargo's build directory. No network code in any of them |
| Network code in the libraries | Searched all 83. Nothing opens a connection. `mio` contains socket wrappers that are compiled in, and Kevin never calls them. In `rustix` and `sysinfo` the network parts sit behind features that are off. `serde` and `log` only know how to print an address |
| Programs the libraries start | One: `crossterm` runs `tput` to ask for the terminal size when the normal system call fails |
| Licences | MIT, Apache-2.0 or as permissive (Zlib, Unlicense, Boost, Unicode). Nothing copyleft. All fit an MIT project |

**How widely used**

| Downloads to date | Crates |
|---|---|
| Over 1 billion | 45 |
| 250 million to 1 billion | 24 |
| 100 to 250 million | 5 |
| Under 100 million | 9 |

The nine under 100 million:

| Crate | Downloads | What it is | Who can publish it | `unsafe` in it |
|---|---|---|---|---|
| `vt100` | 30 M | the terminal emulator | one person (Jesse Luehrs) | none |
| `ratatui-core` | 47 M | ratatui | the ratatui organisation: three maintainers and a team. Releases are published by the project's CI | none |
| `ratatui-widgets` | 45 M | ratatui | same | none |
| `ratatui-crossterm` | 45 M | ratatui | same | none |
| `kasuari` | 47 M | ratatui's layout solver | same | none |
| `instability` | 91 M | a ratatui helper macro | same | none |
| `line-clipping` | 46 M | line clipping for ratatui's drawing canvas | one ratatui maintainer and the ratatui team | none |
| `unicode-truncate` | 96 M | cuts text to a width, for ratatui | one person | none |
| `objc2-io-kit` | 56 M | macOS only. Bindings to an Apple system library, used by `sysinfo` | two people | yes. It is all bindings |

The ratatui parts look small because ratatui was only split into parts with version 0.30. `ratatui` itself has 89 million downloads and 7,791 published crates depend on it. Every one of those builds compiles these same parts.

**Independent reviews.** Nine organisations publish records of the crates they have reviewed for their own products: Google, Mozilla, the Bytecode Alliance, Zcash, ISRG (Let's Encrypt), Embark, Fermyon, Ariel OS and Actix. Matched against our 83:

| | Crates |
|---|---|
| This exact version reviewed by at least one of them | 16 |
| Not this version, but one of them trusts this publisher for this crate | 23 |
| Earlier versions reviewed | 30 |
| No published review | 14 |

The 14 with no published review: eight that come with ratatui (`ratatui-core`, `ratatui-widgets`, `ratatui-crossterm`, `kasuari`, `instability`, `line-clipping`, `unicode-truncate`, `lru`) and six that are in every set this plan considered (`vt100`, `sysinfo`, `signal-hook`, `signal-hook-mio`, `regex-lite`, `objc2-io-kit`). "No published review" means none of those nine organisations ships the crate in a product. It is not a finding against the crate.

**What this check cannot show.** The 83 crates hold about 1.2 million lines, half of them operating-system bindings. Nobody has read all of it, and no scan proves that nothing bad is in there. The check shows that nothing is known to be wrong, that nearly all of it is in very wide use, and that nothing in it reaches for the network. The places with the least outside scrutiny are:

- **`vt100`**: the least used crate, one maintainer, no outside review, and it is the code that reads whatever an agent prints. In its favour: 3,800 lines and no `unsafe`, so a bug in it can give a wrong screen or a panic, but not corrupted memory. A panic takes the manager down through the kill-on-drop path in 3.3, so no agent is left running.
- **`sysinfo`**: one maintainer (Guillaume Gomez, a long-standing member of the Rust project), and a lot of `unsafe`, because it calls operating-system interfaces directly. 286 million downloads, 2,480 crates depend on it. If it ever has to go, reading `/proc` on Linux and running `ps` on macOS would replace it with about 200 lines of our own.
- **One-person crates**: 46 of the 82 crate names can be published by a single account. That includes 24 of the 44 with over a billion downloads. It is how the Rust ecosystem is built, and it is why 10.8 never takes a new release automatically.

### 10.8 What keeps it that way

- **Locked versions and checksums.** `Cargo.lock` is committed and holds a SHA-256 for every crate. Builds use `cargo build --release --locked`. Cargo then refuses to pick any other version, and refuses a download whose checksum differs. A version published on crates.io cannot be changed afterwards.
- **Nothing newer than 14 days.** No version enters `Cargo.lock` until it has been public for 14 days. Most bad releases are found and pulled within days. On 2026-12-28 this meant stepping eleven crates back to an earlier release (`bitflags`, `indoc`, `kasuari`, `libc`, `line-clipping`, `proc-macro2`, `rustix`, `smallvec`, `syn` 3, `thiserror`, `thiserror-impl`). None of the older versions has an advisory. The one exception to the rule is a release that fixes an advisory.
- **Upgrades are deliberate.** They happen on the Mac, as their own commit, never as a side effect of a build.
- **The check can be repeated.** M0 adds `tools/dep_check.py`: Python standard library only, like `hello_mcp.py`. It reads `Cargo.lock` and repeats the checks in 10.7. It needs the network, so it is for the Mac, it is not part of the build, and nothing on the work machine runs it.
- **One floor to remember.** `serde_json` must not go below 1.0.157. Three advisories from 2026-12-06 are fixed there. `Cargo.toml` states that minimum.

### 10.9 The 83

Each line of this list was checked as in 10.7. `linux-raw-sys` is compiled on Linux only. `objc2-core-foundation` and `objc2-io-kit` are compiled on macOS only. `syn` is present in two major versions.

```text
allocator-api2 0.2.22        arrayvec 0.7.9               bitflags 2.13.2
castaway 0.2.4               cfg-if 1.0.5                 compact_str 0.9.1
convert_case 0.10.0          crossterm 0.29.0             darling 0.24.1
darling_core 0.24.1          darling_macro 0.24.1         derive_more 2.1.1
derive_more-impl 2.1.1       document-features 0.2.12     either 1.19.0
equivalent 1.0.3             errno 0.3.15                 foldhash 0.2.0
hashbrown 0.17.2             heck 0.5.0                   ident_case 1.0.1
indoc 2.0.8                  instability 0.3.14           itertools 0.14.0
itoa 1.0.19                  jiff 1.1.1                   jiff-core 1.1.1
kasuari 0.4.13               libc 0.2.191                 line-clipping 0.3.8
linux-raw-sys 0.12.1         litrs 1.1.0                  lock_api 0.4.14
log 0.4.35                   lru 0.18.5                   memchr 2.8.4
mio 1.2.6                    objc2-core-foundation 0.3.2  objc2-io-kit 0.3.2
parking_lot 0.12.5           parking_lot_core 0.9.12      proc-macro2 1.0.107
quote 1.0.47                 ratatui-core 0.1.2           ratatui-crossterm 0.1.2
ratatui-widgets 0.3.2        regex-lite 0.1.9             rustc_version 0.4.1
rustix 1.1.6                 rustversion 1.0.23           ryu 1.0.23
scopeguard 1.2.0             semver 1.0.28                serde 1.0.230
serde_core 1.0.230           serde_derive 1.0.230         serde_json 1.0.157
serde_spanned 1.1.3          signal-hook 0.3.18           signal-hook-mio 0.2.5
signal-hook-registry 1.4.9   smallvec 1.16.6              static_assertions 1.1.0
strsim 0.11.1                strum 0.28.0                 strum_macros 0.28.0
syn 2.0.119                  syn 3.0.10                   sysinfo 0.40.5
thiserror 2.0.21             thiserror-impl 2.0.21        toml 1.2.3
toml_datetime 1.1.3          toml_parser 1.1.7            toml_writer 1.2.0
unicode-ident 1.0.27         unicode-segmentation 1.14.0  unicode-truncate 2.0.1
unicode-width 0.2.3          vt100 0.18.1                 vte 0.15.0
winnow 1.0.5                 zmij 1.0.23
```

## 11. No network: the rule and how it is proven

Added 2026-12-28. The spec already lists "no networking of any kind at runtime" as a non-goal. This section turns that from an intention into something every build is tested for.

### 11.1 The rule

No Kevin process ever opens a network connection, sends a packet, or looks up a host name. That covers the manager, the `kevin` commands, the MCP shim, the hidden `__pty-exec` step and `fake-agent`. The only sockets Kevin has are Unix sockets, which are files on this machine: `~/.kevin/kevin.sock`, and unnamed pairs inside one process that wake a thread when a signal arrives.

Where the data Kevin handles goes:

| Data | Where it goes |
|---|---|
| The task text | A file under `~/.kevin/tasks/`, and from there to the agent process Kevin starts |
| What an agent prints | Kevin's memory, for the screen. Also a file under `~/.kevin/pty/` when `record_pty` is on. It is off by default |
| What is typed while attached | The agent's terminal |
| Log lines | `~/.kevin/kevin.log` |
| CPU and memory figures (the "telemetry" view) | Read from this machine's process table and drawn on screen. Not stored and not sent. The word means a local display here |
| Findings files | Written by the agent into the vault. Kevin only reads them |

### 11.2 What the rule does not cover

- **The agent CLI itself.** `devin-fed` is a separate program that talks to its model service over the network. That is its job, and it does so whether or not Kevin starts it. Kevin hands an agent the task text, a terminal, the environment Kevin itself was started with, and three variables (`KEVIN_AGENT`, `KEVIN_AGENT_ID`, `KEVIN_FINDINGS`). Kevin does not add to what an agent can reach. In v1 it does not limit it either.
- **Cargo, at build time.** The first build downloads the crates from crates.io. After that the build works offline. Checked today with `cargo build --release --locked --offline`.
- **`tools/dep_check.py`.** It asks public databases about public crate names and versions. It is run by hand, on the Mac only.

### 11.3 What was checked today

The subject was a test program that uses all fifteen dependencies the way Kevin will: a request and reply over a Unix socket, config parsing, a pattern match, local time, a read of the process table, a PTY, terminal parsing, signals, drawing, and raw mode with key reading on a real terminal.

| Check | Result |
|---|---|
| Libraries the compiled binary links | Four system libraries (`libSystem`, `libiconv`, `CoreFoundation`, `IOKit`). No networking library |
| System functions the binary is able to call | The plain socket calls that a Unix socket needs. **No name-lookup function at all**: `getaddrinfo`, `gethostbyname` and the like are absent, so the binary has no way to turn a host name into an address. No datagram send functions either |
| Run inside a macOS sandbox that kills the process at its first network operation. Only a Unix socket in one directory is allowed | Ran to the end, both plain and on a real terminal |
| Control: the same sandbox against a deliberate TCP connect, UDP send and name lookup | All three killed on the spot |

This is evidence about the dependencies and the method. Kevin itself does not exist yet, so the proof for Kevin is the tests in 11.4.

### 11.4 How every build is held to it

1. **Kevin's own code cannot contain network code.** `#![forbid(unsafe_code)]` in the crate means it cannot call the system's socket functions directly. A clippy rule (`disallowed-types` in `clippy.toml`) bans the standard library's network types. `cargo clippy -- -D warnings` fails if one appears. Both are plain cargo.
2. **No dependency is a network client**, and the set is locked (10.7, 10.8). `tools/dep_check.py` repeats the search for network code on every upgrade.
3. **The built binaries are inspected.** A test reads `kevin` and `fake-agent` and fails if a name-lookup or datagram function is among the things they can call.
4. **Every test runs with the network forbidden.** The test helper starts each Kevin process inside a guard, so the whole suite doubles as the proof:
   - macOS: `sandbox-exec`, which ships with the system, with the profile from 11.3. A network attempt kills the process and the test fails. This runs at every milestone.
   - Linux and WSL: `strace`, which records every socket call of the manager and of everything it starts. The test fails on any socket that is not a Unix socket. It needs `strace` installed (`sudo apt install strace`). When `strace` is missing the test fails with that message. It does not pass silently. It cannot run on the Mac, so its first run is in WSL or in CI.
5. **It can be checked by hand on the work machine**, against the real binary. The README has a short section with the commands. The main one, in WSL: start Kevin under `strace -f -e trace=network -o kevin.trace`, use it with `fake-agent`, quit, and look for any line that does not say `AF_UNIX`. With the real agent CLI the trace also holds the agent's own connections, under the agent's process id. The README shows how to filter by process.
