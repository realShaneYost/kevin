# Kevin: design spec

| | |
|---|---|
| Status | Draft 0.1, ready to build from |
| Date | 2026-12-28 |
| Name | Kevin. The command is `kevin` |
| Language | Rust |
| Targets | Linux under WSL2 (where it runs for real), macOS (where it is developed) |

## 1. Summary

`kevin` is a terminal program that launches, watches and manages background coding-agent sessions, so that one **main session** stays free to talk to.

It runs in its own terminal pane next to the main session. The main session asks it to start agents through MCP tools. Each agent is a full, separate agent CLI process (at work: `devin-fed`) running in its own pseudo-terminal that `kevin` owns. The pane shows every agent with a status, lets you jump into any one of them to read and type, and closes them down when they finish. Results come back as short markdown **findings files** in the notes vault, which the main session reads only when it needs them.

## 2. The problem

The main session is started from the root of an Obsidian notes vault and runs all day. Work gets delegated to subagents. With the agent CLI's built-in subagents this is clunky:

- A foreground subagent pauses the parent until it finishes. A background one runs in parallel, but the parent is notified automatically when it completes, which lands in the middle of whatever the main conversation is doing. (Devin CLI subagents docs, see References.)
- A background subagent cannot ask for new tool permissions. Anything not already approved is denied.
- Switching between subagent views and the main view is done with keys inside one session, and it is easy to lose track of who is doing what past two agents.

What is wanted instead: one main session that is never paused and never interrupted, any number of agents working in the background, one place to see them all, and a quick way to step into any one of them.

One thing that is *not* lost by doing it this way: a built-in subagent does not inherit the parent's conversation history either. It shares tools and codebase context and runs its own conversation. So an agent started by `kevin` in the same directory starts with the same knowledge a built-in subagent would have. In both cases the task prompt is the bridge.

## 3. Goals and non-goals

### Goals

1. The main session is never blocked by an agent and never receives unrequested output from one.
2. The main session can start agents, list them and fetch their results by itself, through MCP tools. The user only ever talks to the main session (dictation friendly).
3. One pane shows all agents and their state, and lets the user attach to any agent's live session and type into it.
4. Agents start in the same directory as the main session, so they see the same vault, symlinks and instruction files.
5. Results persist as files in the vault, so they survive restarts and can be read tomorrow, by the main session or in Obsidian.
6. The whole thing can be built and tested on a machine that does not have the agent CLI installed.
7. Agents that finish are closed cleanly. No orphaned processes.

### Non-goals for v1

- Not a general terminal multiplexer. No splits, no arbitrary shells.
- No Windows-native support. WSL2 only on Windows.
- No remote agents, no networking of any kind at runtime.
- Agents do not survive the manager exiting (see 6.4).
- No hard enforcement of note locking (see section 12). No token accounting (see section 14).
- The manager never interprets a task or reads notes. It is plumbing.

## 4. Constraints

- **Work machine**: WSL2. The agent CLI there is invoked as `devin-fed`, not `devin`. The repo must build and run there with nothing but a Rust toolchain. No runtime network calls, no telemetry, no update checks.
- **Dev machine**: macOS, no agent CLI installed. Everything must be testable against the bundled fake agent.
- **Confirmed on the work machine (2026-12-28)**: `devin-fed mcp add hello -- python3 /path/hello_mcp.py` registered a custom stdio MCP server ("Added MCP server hello to local project config"), a new session listed its tool and called it, and `devin-fed mcp remove hello` removed it. So custom local MCP servers are allowed there. The test server is in `tools/hello_mcp.py`.
- **Not yet confirmed there**: everything in section 21.

## 5. Terms

| Term | Meaning |
|---|---|
| Main session | The one agent CLI session the user talks to all day. Not managed by `kevin`. |
| Agent | A separate agent CLI process started and owned by `kevin`. |
| Manager | The long-running `kevin` process: TUI, agent registry, PTY owner. |
| Shim | A short-lived `kevin mcp` process that the main session starts. It speaks MCP on stdio and forwards to the manager. |
| PTY | Pseudo-terminal. A kernel pipe pair that makes a child process believe it is attached to a real terminal (POSIX `posix_openpt`, `pty(7)`). |
| Screen | The manager's in-memory grid of what an agent's terminal currently shows, rebuilt by parsing the agent's output. |
| Findings file | The markdown file an agent writes as its last step. |
| Vault | The notes repository root the main session is started from. |

## 6. Architecture

### 6.1 Why two processes

A stdio MCP server is started *by its client*, as a child process, and talks over that child's stdin and stdout. So the thing the main session talks to cannot be the TUI in the other pane: the main session would have to have launched it.

The answer is one binary with two roles. The **manager** is the TUI the user starts in a pane. It owns the agents and listens on a Unix domain socket. The **shim** is what the agent CLI launches as its MCP server. It holds no state. It translates each MCP tool call into one request on the socket and returns the reply.

```mermaid
flowchart LR
  subgraph A["Pane A"]
    Main["Main session<br/>(devin-fed)"]
  end
  subgraph B["Pane B"]
    Mgr["kevin manager<br/>TUI + registry + PTY owner"]
  end
  Main -- "stdio, JSON-RPC 2.0 (MCP)" --> Shim["kevin mcp<br/>(shim)"]
  Shim -- "Unix socket, NDJSON" --> Mgr
  Cli["kevin spawn / list / result<br/>(CLI fallback)"] -- "Unix socket" --> Mgr
  Mgr -- PTY --> A1["Agent: devin-fed"]
  Mgr -- PTY --> A2["Agent: devin-fed"]
  A1 -- writes --> F[("agents/findings/*.md<br/>in the vault")]
  A2 -- writes --> F
  Mgr -. watches .-> F
  Main -. "may also read directly" .-> F
```

### 6.2 Data flow for one agent

1. The user says to the main session: "spin up an agent to clean up that note."
2. The main session calls the MCP tool `spawn_agent`. The shim forwards it.
3. The manager allocates a PTY, writes the task file, starts the agent CLI in the vault root, adds a row to the list, and replies immediately with the agent's name and findings path. The tool call is over in milliseconds. The main session is back with the user.
4. A reader thread pulls bytes from the PTY and feeds them to a terminal parser, which keeps the agent's Screen up to date. The same bytes drive the telemetry counters.
5. If the agent needs the user, the row turns yellow. The user attaches, answers, detaches.
6. The agent writes its findings file as its last step. The manager sees the file, marks the agent done, and closes it.
7. Later the main session calls `get_result`, or simply reads the file.

### 6.3 The socket protocol

- Unix domain socket at `~/.kevin/kevin.sock`, mode `0600`. Override with `KEVIN_SOCKET` or the config file. One manager per user in v1.
- Newline-delimited JSON, one request and one response per connection. No streaming.
- On startup the manager refuses to start if a live manager already answers on the socket, and removes a stale socket file if nothing answers.

```json
{"op": "spawn", "name": "uart-timeout", "task": "...", "claims": ["projects/telemetry/uart.md"]}
{"ok": true, "agent": {"name": "uart-timeout", "state": "starting", "findings_path": "agents/findings/2026-12-28-uart-timeout.md"}}

{"op": "list"}
{"ok": true, "agents": [{"name": "uart-timeout", "state": "needs_input", "task": "...", "running_secs": 708, "last_output_secs": 190, "findings_path": "..."}]}

{"op": "result", "name": "uart-timeout"}
{"ok": true, "finished": false, "state": "needs_input", "tail": ["...last screen lines..."]}

{"op": "send", "name": "uart-timeout", "text": "3\r"}
{"ok": true}

{"op": "close", "name": "uart-timeout"}
{"ok": false, "error": "no agent named uart-timeout"}
```

`send` writes text to an agent's PTY as if it had been typed. It exists for tests and scripting. It is deliberately **not** an MCP tool in v1: the main session should not answer an agent's question on the user's behalf.

### 6.4 Lifetime

The manager owns the PTYs, so agents live exactly as long as the manager. Quitting with agents still running asks for confirmation, then closes each one (section 7.5). A crash of the manager sends `SIGHUP` to the agents through the closing PTY, which is the normal terminal-hangup behaviour. A detached daemon that outlives the TUI is a possible v2.

## 7. Agent lifecycle

### 7.1 States

```mermaid
stateDiagram-v2
  [*] --> Starting
  Starting --> Working: first output
  Starting --> Failed: could not start
  Working --> Quiet: screen unchanged for quiet_after
  Quiet --> Working: screen changes
  Quiet --> NeedsInput: a waiting pattern matches
  NeedsInput --> Working: screen changes
  Working --> Done: findings file written
  Quiet --> Done: findings file written
  NeedsInput --> Done: findings file written
  Done --> Closed: exit sent and process ended
  Working --> Exited: process ended, no findings
  Quiet --> Exited: process ended, no findings
  NeedsInput --> Exited: process ended, no findings
  Closed --> [*]
  Exited --> [*]
  Failed --> [*]
```

| State | Shown as | Meaning |
|---|---|---|
| `starting` | starting | Process launched, nothing printed yet. |
| `working` | ● working | The screen changed recently. |
| `quiet` | ◌ quiet | Alive, but the screen has not changed for `quiet_after`. Could be thinking, could be stuck, could be waiting. |
| `needs_input` | ▲ needs input | Quiet, and the screen matches a configured waiting pattern. |
| `done` | ✓ done | Findings file exists. |
| `closed` | ✓ done | Done, and the process has been shut down. |
| `exited` | ✗ exited | The process ended without writing findings. |
| `failed` | ✗ failed | The process could not be started. |

Be honest in the UI: `quiet` and `needs_input` are different claims. Without a matching pattern the manager does not know the agent is waiting, only that it is silent. It says "quiet".

### 7.2 Starting an agent

- Working directory: `launch_dir` from config (the vault root). Same place the main session is started, so the agent CLI loads the same instruction files and sees the same symlinked folders.
- Environment: inherited, plus `KEVIN_AGENT=<name>` and `KEVIN_FINDINGS=<absolute findings path>`. `TERM=xterm-256color`.
- PTY size: the size the attached view would give it (pane size minus the two bars), so the agent's layout does not jump when the user attaches.
- Command: `agent_cmd` plus `agent_args` from config, plus the task (7.3).

### 7.3 Delivering the task

The manager writes the full task text (preamble + the caller's task) to `~/.kevin/tasks/<date>-<name>.md` and starts the agent with it. Three delivery modes, chosen in config:

| `task_delivery` | Command line | Notes |
|---|---|---|
| `prompt_file` (default) | `devin-fed --prompt-file <task file>` | Documented flag: loads the initial prompt from a file. No quoting or length worries. |
| `arg` | `devin-fed -- <task text>` | Documented form: positional prompt starts an interactive session with that first message. |
| `type` | `devin-fed`, then paste | Fallback that needs no flags: wait for the first quiet period, write the task into the PTY wrapped in bracketed-paste markers (`ESC[200~` ... `ESC[201~`), then send Enter. |

Do **not** use `-p` / `--print`. That is single-turn, non-interactive mode. Agents here must be normal interactive sessions so the user can attach and answer questions.

### 7.4 The task preamble

Prepended to every task. Editable in config. Default:

```text
You are a background agent started by kevin. Nobody is watching this
session live, so work on your own and only stop to ask when you truly cannot
continue.

Rules:
1. Only edit the notes or files named in the task. Do not touch others.
2. When the work is finished, write your findings to this file as your very
   last step: {findings_path}
   Use this layout: a one-line summary, then "## What I found", then
   "## What I changed" (list files), then "## Open questions". Keep it short.
   The main session will read it later, so write for a reader who has not
   seen this conversation.
3. After writing the findings file, stop. Do not start new work.

Task:
{task}
```

### 7.5 Finishing and closing

- **Done detection**: the manager watches the findings directory. When the agent's findings file exists and has been unmodified for `done_grace` (default 5 s), the agent is `done`.
- **Auto close** (default on): once done, the manager writes `exit_input` (default `/exit\r`, a documented slash command) to the PTY. If the process is still alive after `exit_timeout` (default 10 s) it sends `SIGTERM` to the agent's process group, then `SIGKILL` after another 5 s.
- **Manual close** (`x` in the dashboard, or the `close` op): same sequence, with a confirmation if the agent is not done.
- After the process ends the manager keeps the row, the final Screen and the scrollback until the user dismisses it or the manager exits, so a finished agent can still be attached read-only.
- Child processes the agent started (a build, a test run) are in its process group and go down with it.

## 8. Status detection

Everything is derived from three things the manager already has: the byte stream, the parsed Screen, and the findings directory.

| Signal | How | Used for |
|---|---|---|
| Activity | Compare the Screen's text (not colours) once a second. A change is activity. | `working` vs `quiet`, "last output" time |
| Waiting | When quiet, test the last `waiting_scan_lines` non-empty Screen lines against each regex in `waiting_patterns`. | `needs_input` |
| Finished | Findings file exists and is stable. | `done` |
| Gone | `waitpid` on the child. | `exited`, exit code |

Notes:

- Comparing Screen *text* rather than raw bytes means a blinking cursor does not count as activity. A spinner that changes glyph does count, which is right: a spinner means it is alive.
- Tool-permission prompts are a kind of waiting. They need a pattern too.
- `waiting_patterns` ships **empty** for the real agent CLI, because its exact prompts are not known yet. Until they are filled in on the work machine, agents show `quiet` instead of `needs input`. The tuning procedure is in section 20.
- The fake agent prints known markers, and the test config has patterns for them, so the whole path is tested on the dev machine.

## 9. MCP interface

The shim is a standard MCP server over stdio (JSON-RPC 2.0, newline-delimited). It offers three tools. The description strings below are part of the design: they are how the main session learns the rules. Use them verbatim.

### 9.1 `spawn_agent`

```json
{
  "name": "spawn_agent",
  "description": "Start a background agent in its own separate session and return immediately. Use this for any task that can run on its own while you keep working with the user. The agent starts with no memory of this conversation: it only knows what you put in `task`. So write the task as a complete brief. Name the exact files or notes to work on, and point to any notes it should read first for background (for example today's journal entry or a project note) by path. This call does not wait for the work. Do not poll list_agents waiting for the agent to finish, and do not wait for it. Go straight back to the user. The user watches agents in their own pane and will tell you when to fetch a result.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "task": {"type": "string", "description": "The complete brief for the agent."},
      "name": {"type": "string", "description": "Optional short name, lowercase words joined by hyphens, like uart-timeout. One is made from the task if omitted."},
      "claims": {"type": "array", "items": {"type": "string"}, "description": "Optional vault-relative paths of notes or files the agent will edit."}
    },
    "required": ["task"]
  }
}
```

Returns text: `Started agent uart-timeout. It will write its findings to agents/findings/2026-12-28-uart-timeout.md. You do not need to wait for it.` If any `claims` path is already claimed by a running agent, the call still succeeds in v1 and the text adds a warning naming the other agent.

Names: `[a-z0-9-]{1,32}`. On a clash the manager appends `-2`, `-3`.

### 9.2 `list_agents`

```json
{
  "name": "list_agents",
  "description": "List the background agents and their current state. Call this when the user asks what is running or what has finished. Do not call it in a loop to wait for an agent.",
  "inputSchema": {"type": "object", "properties": {}}
}
```

Returns one line per agent: name, state, running time, time since last output, findings path, first 80 characters of the task.

### 9.3 `get_result`

```json
{
  "name": "get_result",
  "description": "Fetch what a background agent found. If the agent has finished, this returns its findings file. If it has not, this says so and shows its current state and the last few lines of its screen. Only call this when you need the result for what the user is asking now.",
  "inputSchema": {
    "type": "object",
    "properties": {"name": {"type": "string", "description": "The agent's name."}},
    "required": ["name"]
  }
}
```

Returns the findings file text, capped at `result_max_bytes` (default 32 KB) with a note and the path if it was cut. Works for agents from earlier days too: if no live agent has that name, look for the newest findings file ending in `-<name>.md`.

### 9.4 Errors

Failures are returned as tool results with `isError: true` and a sentence the model can act on, not as JSON-RPC protocol errors.

- Manager not running: `kevin is not running. Ask the user to start it by running "kevin" in a terminal pane, then try again.`
- Unknown agent: `No agent named X. Known agents: a, b, c.`
- At capacity: `Already running N agents (the limit). Ask the user before starting more.`

### 9.5 Recursion guard

Agents start in the vault, so they load the same project MCP config and start their own shim. A shim that finds `KEVIN_AGENT` in its environment is running inside an agent, and offers **no tools**. Agents cannot spawn agents in v1. (This relies on the agent CLI passing its environment to MCP servers. See section 21. If it does not, the manager also rejects a `spawn` whose socket peer is a descendant of one of its own agents.)

## 10. Command line

```text
kevin                    start the manager (TUI) in this terminal
kevin mcp                run as the stdio MCP shim (started by the agent CLI)
kevin spawn [--name N] [--claim PATH]... <task...>
kevin list [--json]
kevin result <name>
kevin close <name>
kevin send <name> <text> write text to an agent's terminal (tests and scripting)
kevin dump <name>        print an agent's current Screen as plain text (for tuning patterns)
kevin doctor             check config, socket, agent_cmd on PATH, findings dir writable
```

`spawn`, `list`, `result`, `close` and `send` go through the same socket as the MCP tools. They are the fallback if MCP is ever unavailable: the main session can run them as shell commands.

## 11. Findings files

- Directory: `findings_dir` in config, default `agents/findings` inside the vault.
- Name: `YYYY-MM-DD-<agent name>.md`. The date makes cleanup one sweep and sorts well in Obsidian.
- Written by the agent, not the manager. The manager only tells the agent the path and watches for the file.
- They are scratch space. The daily journal is the real record. Deleting a findings file breaks nothing: `get_result` just says it is not there.
- The dashboard's Findings box lists the newest files across all agents with the first line of each. It does not follow the selected agent.

Suggested layout (it is what the preamble asks for):

```markdown
One-line summary of the answer.

## What I found
...

## What I changed
- path/to/file.md

## Open questions
...
```

## 12. Two agents, one note

Two agents editing the same note at once means the last write wins. The rule comes in two strengths.

- **v1, soft**: the preamble tells each agent to edit only what its task names. `spawn_agent` accepts `claims`, shows them in the Task box, and warns in its reply if a running agent already claims the same path. Nothing is blocked.
- **Later, hard**: the manager refuses to start an agent whose claims overlap a running agent's. Only build this if the soft rule turns out not to be enough.

## 13. The TUI

Three views. Mockups are in `mockups/` as SVG, with PNG copies. All numbers and names in them are sample data.

| View | File | How you get there |
|---|---|---|
| Dashboard | `mockups/dashboard.svg` | Start screen. `ctrl-]` from attached, `esc` from telemetry. |
| Attached | `mockups/attached.svg` | `enter` or a digit on the dashboard. |
| Telemetry | `mockups/telemetry.svg` | `t` on the dashboard. |

### 13.1 Dashboard

- **Top bar**: name, vault path, counts by state.
- **Agents** (left): one two-line row per agent. Glyph, name, state, running time; second line is the task's first line. Agents that need input sort to the top. The list scrolls when there are more agents than rows. Nothing else on the dashboard scrolls.
- **Findings** (left, below): newest findings files, any agent.
- **Task** (right): the selected agent's name, state, full task (wrapped, cut with an ellipsis after four lines), start time, pid, working directory, claims.
- **Telemetry** (right): for the selected agent. Leads with *last output* as a large number, then *waiting on you* as a large yellow number that is only present while the agent is in `needs_input`, then the output-rate bars for the last ten minutes. One thin line under that with CPU, memory and tokens as plain numbers.
- **Last output** (right): the last lines of the selected agent's Screen that fit the box. Fixed, no scrolling. It is a peek, so the user can read what an agent is asking without attaching.
- **Bottom**: shim/server status line, then key hints.

The test for anything on this view: does it help decide which agent needs attention right now? If it is only interesting, it goes on the telemetry view.

### 13.2 Attached

- The agent's own terminal UI fills the pane between two one-line bars. `kevin` draws nothing inside that area. It renders the agent's Screen cell for cell.
- **Top bar**: detach hint, agent name, state, running time, "agent 2 of 5".
- **Bottom strip**: every agent as a numbered chip with its state glyph, so the user can see another agent turn yellow while attached.
- **Keys**: every key goes to the agent except one, the detach key (`ctrl-]`, the telnet escape, configurable). To send a literal `ctrl-]` to the agent, press it twice.
- There are deliberately no other intercepted keys. The agent CLI uses `ctrl-n`, `ctrl-p`, `ctrl-b`, `esc` and others itself. Switching agents is `ctrl-]` then a digit: detach, then attach by number from the dashboard.
- A finished agent can be attached read-only. Keys other than detach are ignored and the top bar says "finished".
- **Resize**: when the pane size changes, resize the PTY (`TIOCSWINSZ`) of the attached agent at once and of the others lazily, and resize each parser's grid.
- **Scrollback**: the parser keeps `scrollback_lines` (default 5000) per agent. First see how the agent CLI's own scrolling behaves inside the frame. Only if that is not enough, add a scroll mode on the dashboard side (`ctrl-]` then `PageUp`). Not in v1.

### 13.3 Telemetry

Full pane. Top half is a table with one row per agent: state, last output, waiting time, output-rate sparkline, CPU, memory, tokens. Waiting agents sort to the top. Finished agents show their findings file name and peak memory instead of graphs. Bottom half is four larger charts for the highlighted row: output rate, CPU, memory, token total. Below the charts, a row of plain facts. Bottom line: whole-machine CPU and memory.

Only the table scrolls, and only when there are more agents than rows.

### 13.4 Keys

| Where | Key | Action |
|---|---|---|
| Dashboard | `↑` `↓` / `k` `j` | Select agent |
| Dashboard | `enter` | Attach to selected |
| Dashboard | `1`-`9` | Attach to agent by number |
| Dashboard | `t` | Telemetry view |
| Dashboard | `n` | New agent (one-line task prompt, for use without the main session) |
| Dashboard | `x` | Close selected (confirm if not done) |
| Dashboard | `d` | Dismiss a finished agent's row |
| Dashboard | `f` | Show the selected agent's findings file in a read-only overlay |
| Dashboard | `q` | Quit (confirm if agents are running) |
| Attached | `ctrl-]` | Detach to dashboard |
| Attached | `ctrl-]` `ctrl-]` | Send a literal `ctrl-]` to the agent |
| Telemetry | `↑` `↓` | Select row |
| Telemetry | `enter` | Attach |
| Telemetry | `s` | Cycle sort: waiting, state, name, cpu |
| Telemetry | `w` | Cycle time window: 10 min, 1 h, since start |
| Telemetry | `esc` | Back to dashboard |

### 13.5 Theme

Nord. Use 24-bit colour, and fall back to the nearest 256-colour entries when `COLORTERM` is not `truecolor` or `24bit`.

| Role | Nord | Hex |
|---|---|---|
| Background | nord0 | `#2E3440` |
| Bars | nord1 | `#3B4252` |
| Selected row | nord2 | `#434C5E` |
| Borders | nord3 | `#4C566A` |
| Text | nord4 | `#D8DEE9` |
| Bright text | nord6 | `#ECEFF4` |
| Working, keys | nord8 | `#88C0D0` |
| Panel titles, output bars | nord9 | `#81A1C1` |
| Failed, exited | nord11 | `#BF616A` |
| Needs input | nord13 | `#EBCB8B` |
| Done, memory | nord14 | `#A3BE8C` |
| Tokens | nord15 | `#B48EAD` |
| Dim labels | (derived) | `#A7B1C2` |

nord3 is too dark for text on nord0. Use the derived dim colour for labels. State is never shown by colour alone: each state has its own glyph and word.

### 13.6 Layout rules

- Minimum usable size 100 x 28 cells. Below that, show a single "pane too small" line instead of a broken layout.
- Under 140 columns the dashboard drops the Findings box and lets the Agents list take the full left column height.
- Redraw on events (agent output, key, resize, one-second tick). Cap at about 30 frames a second. Idle CPU for the manager should be near zero.

## 14. Telemetry

| Metric | Source | Sampled | Dashboard | Telemetry view |
|---|---|---|---|---|
| Last output | Time of the last Screen text change | 1 s | Large number | Column, fact |
| Waiting on you | Time since entering `needs_input` | 1 s | Large number, only while waiting | Column, fact |
| Output rate | Newlines in the PTY stream per 10 s bucket, shown per minute | continuous | Bars, 10 min | Sparkline, chart |
| CPU | Agent process plus all descendants | 2 s | Number | Sparkline, chart |
| Memory (RSS) | Agent process plus all descendants | 2 s | Number | Sparkline, chart |
| Peak memory | Running maximum | 2 s | | Column for finished agents |
| Uptime | Since spawn | 1 s | Row, Task box | Fact |
| Child processes | Descendant count | 2 s | | Fact |
| Output total | Lines since spawn | continuous | | Fact |
| Machine CPU, memory | Whole WSL instance | 2 s | | Bottom line |
| MCP uptime, calls today | Manager counters | on event | Bottom line | Bottom line |
| Tokens | Not available in v1 | | "not available yet" | Column and chart, empty |

- History: a ring buffer per agent per metric, 360 buckets of 10 s (one hour), plus coarser one-minute buckets since start.
- CPU and memory are per agent, not per machine. The model's thinking happens on a server, so a thinking agent sits near zero. A jump means it ran something heavy locally.
- On Linux these come from `/proc/<pid>/stat` and `/proc/<pid>/statm` (see `proc(5)`). Use a cross-platform crate so the same code runs on macOS for development.
- **Tokens**: store as `Option<u64>` and render "not available yet" when `None`. Two leads to try on the work machine, neither built in v1: an optional `token_pattern` regex applied to the Screen, and the agent CLI's `--export` flag, which writes the conversation to a file after each turn and may carry usage.

## 15. Configuration

Looked up in this order: `--config <path>`, `./kevin.toml`, `~/.config/kevin/config.toml` (XDG Base Directory). Every key has a default, so the file is optional.

```toml
# Where agents start. Normally the notes vault root.
launch_dir = "~/notes"

# How to start one agent. On the work machine: "devin-fed".
agent_cmd = "devin-fed"
agent_args = []                    # e.g. ["--permission-mode", "accept-edits"]
task_delivery = "prompt_file"      # prompt_file | arg | type

findings_dir = "agents/findings"   # relative to launch_dir
max_agents = 8

[status]
quiet_after_secs = 20
waiting_scan_lines = 6
waiting_patterns = []              # regexes. Fill in on the work machine.
done_grace_secs = 5

[close]
auto_close = true
exit_input = "/exit\r"
exit_timeout_secs = 10

[ui]
detach_key = "ctrl-]"
scrollback_lines = 5000
theme = "nord"

[mcp]
result_max_bytes = 32768

[task]
# preamble = """..."""             # overrides the built-in preamble. {findings_path} and {task} are filled in.
```

`agent_args` is where the user picks the agents' permission mode. The default is to pass nothing, so agents ask before risky actions and show up as needing input. Do not default to a bypass mode.

## 16. Technology

| Need | Crate | Why |
|---|---|---|
| TUI | `ratatui` with the `crossterm` backend | Immediate-mode widgets, built-in sparkline and chart widgets, runs anywhere crossterm does |
| PTY | `portable-pty` | Spawn a child on a PTY, resize it, read and write it. Used in the `tui-term` examples |
| Terminal parsing | `vt100` | Turns the agent's byte stream (ECMA-48 / VT100 control sequences) into a grid of cells |
| Showing a Screen | `tui-term` | A ratatui widget, `PseudoTerminal`, that paints a `vt100` screen |
| MCP | `rmcp` | The official Rust SDK. Server feature plus the stdio transport feature |
| Async | `tokio` | Needed by `rmcp`. Also the socket and timers |
| Process stats | `sysinfo` | CPU, memory, process tree on Linux and macOS |
| File watching | `notify` | Findings directory |
| CLI | `clap` (derive) | Subcommands |
| Config | `serde`, `toml` | |
| Errors, logs | `anyhow`, `tracing`, `tracing-appender` | Logs go to `~/.kevin/kevin.log`, never to the terminal the TUI owns |
| Patterns | `regex` | Waiting patterns |
| Tests | `insta` | Snapshot tests of rendered buffers |

Versions seen while writing this (2026-12-28): `tui-term` 0.3.4, which builds on the split `ratatui-core` / `ratatui-widgets` crates and wants Rust 1.86 or newer. `rmcp` 3.x, with the features `server`, `macros` and `transport-io`. **Check the current versions and APIs on docs.rs before pinning.** These crates move quickly and `tui-term` describes itself as a work in progress. If `tui-term` is a poor fit, painting a `vt100::Screen` into a ratatui buffer by hand is about a hundred lines: walk the cells, copy symbol, colours and attributes.

Threading model: one blocking reader thread per agent PTY (PTY reads are blocking file reads), sending byte chunks over a channel to the main loop. The main loop owns all state, so there are no locks around the registry. The socket server and the one-second tick are tokio tasks feeding the same channel.

Code style: `rustfmt` with **2-space indentation** (`tab_spaces = 2` in `rustfmt.toml`). `cargo clippy -- -D warnings` clean. No `unsafe` outside what the PTY and signal crates need.

## 17. Repository layout

```text
kevin/
  Cargo.toml
  rustfmt.toml              # tab_spaces = 2
  README.md                 # install, quick start, work-machine setup
  LICENSE
  kevin.example.toml
  docs/
    DESIGN.md               # this file
    PLAN.md                 # the phase 1 plan
    DECISIONS.md            # choices made while building where this spec was silent
    TUNING.md               # how to fill in waiting_patterns on the real agent CLI
    mockups/
  src/
    main.rs                 # clap, subcommand dispatch
    config.rs
    ipc/                    # protocol types, socket server, socket client
    manager/
      mod.rs                # main loop, event channel
      registry.rs           # agents, names, claims
      agent.rs              # one agent: state machine, lifecycle
      pty.rs                # spawn, reader thread, write, resize, kill
      status.rs             # activity, waiting patterns, done detection
      telemetry.rs          # ring buffers, process sampling
      findings.rs           # paths, watcher, reading
    mcp.rs                  # the shim: three tools over stdio
    tui/
      mod.rs  theme.rs  keys.rs
      dashboard.rs  attached.rs  telemetry.rs
      widgets/              # bars, big number, chips
    bin/
      fake-agent.rs
  tests/
    lifecycle.rs  ipc.rs  mcp.rs  status.rs  render.rs
  tools/
    hello_mcp.py            # the smoke test already run on the work machine
```

## 18. Testing without the real agent CLI

### 18.1 The fake agent

`fake-agent` is a small binary in the same repo that behaves like a full-screen agent CLI. It enters the alternate screen, draws a transcript area and a prompt box, and follows a script. It accepts `--prompt-file <file>` and a positional prompt, like the real one, and it honours `/exit`.

| Script | Behaviour |
|---|---|
| `work:<secs>` | Print a line every half second for that long |
| `ask:<text>` | Print the text followed by the marker line `? waiting for input`, then block until a line is typed |
| `finish` | Write the findings file named by `KEVIN_FINDINGS`, print a summary, then idle at the prompt |
| `crash:<code>` | Exit at once with that code |
| `heavy:<secs>` | Start a child process that burns CPU and allocates memory |
| `spinner:<secs>` | Redraw one cell repeatedly without printing lines |
| `silent:<secs>` | Do nothing |

Scripts chain: `--script work:3,ask:"which one?",work:2,finish`. With no script it reads the task and runs `work:5,finish`.

The dev config sets `agent_cmd = "fake-agent"` and `waiting_patterns = ['\? waiting for input']`.

### 18.2 Tests

- **State machine** (unit): feed synthetic events, assert transitions, including findings arriving while waiting, and exit without findings.
- **Lifecycle** (integration): start a headless manager, spawn fake agents through the socket, assert states over time, assert no child processes remain after close and after manager shutdown.
- **MCP** (integration): start `kevin mcp` as a child, send `initialize`, `notifications/initialized`, `tools/list`, `tools/call` as JSON lines, assert the replies. Same shape as `tools/hello_mcp.py`. Include the manager-not-running case and the `KEVIN_AGENT` case (zero tools).
- **Rendering** (snapshot): render each view into a ratatui `TestBackend` at 160x45 and 100x28 with fixed sample data, snapshot with `insta`.
- **Parser** (unit): feed recorded fake-agent output into `vt100`, assert Screen text.
- CI: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` on Linux and macOS.

## 19. Milestones

Each milestone ends with a tagged commit and passing tests. They are grouped into three phases with a stop between them, so the build can be paused, reviewed and picked up again.

| Phase | | Deliverable | Done when |
|---|---|---|---|
| 1 | Plan | No code. A written plan: crate versions checked and pinned, module layout, the event loop, anything in this spec worth questioning | The plan is written to `docs/PLAN.md` and the build stops for review |
| 2 | M0 | Scaffold, config loading, `fake-agent`, CI | `fake-agent --script work:2,finish` runs in a terminal and writes a findings file |
| 2 | M1 | Manager core: PTY spawn, reader threads, `vt100` Screen per agent, registry, socket, the `spawn` / `list` / `result` / `close` / `send` CLI. Dashboard with the Agents list only | Three fake agents started from another terminal appear as rows and reach the right end states |
| 2 | M2 | MCP shim with the three tools, recursion guard, error replies, `doctor` | The scripted MCP test passes. `kevin doctor` passes |
| 2 | M3 | Status detection, findings watcher, auto close. Dashboard complete except telemetry: Task, Findings and Last output boxes | A `work,ask,work,finish` agent, answered with `kevin send`, shows working, needs input, working, done, then closes itself, with no leftover processes |
| 3 | M4 | Attached view: Screen rendering, key passthrough, detach, resize, read-only attach for finished agents | The user can attach to a fake agent in `ask`, type an answer, detach, and the fake agent continues. Resizing the pane reflows it |
| 3 | M5 | Telemetry: sampling, the dashboard box, the full telemetry view | A `heavy` agent's CPU and memory visibly rise. A `silent` agent's last-output timer climbs |
| 3 | M6 | Polish: Nord theme pass, small-pane rules, `dump`, README, TUNING.md | A fresh clone builds with `cargo build --release` and the README gets a new user to a running dashboard |

Phase 2 is the bulk and is routine work. Phase 3 opens with the hardest part, showing a live terminal session inside a pane and passing keys through to it.

## 20. Setting up on the work machine

1. Check the personal repo is allowed on the work machine, then clone and `cargo build --release`. Put `kevin` on `PATH`.
2. In the vault root, create `kevin.toml` with `agent_cmd = "devin-fed"` and the right `launch_dir`.
3. Register the shim, from the vault root: `devin-fed mcp add kevin -- kevin mcp`. Without a scope flag this goes to the local project config, so start the main session from that same folder.
4. Split a pane, run `kevin`.
5. Start a new main session. Ask: "use the list agents tool". It should report no agents.
6. Ask it to spawn a trivial agent ("read today's journal entry and write a two-line summary as your findings"). Watch the row appear. Attach to it. Detach.
7. **Tune the waiting patterns**: when an agent is visibly waiting (a question, a permission prompt), run `kevin dump <name>` in a shell and look at the last few lines. Add a regex for each prompt shape to `waiting_patterns`. Details go in `docs/TUNING.md`.
8. Optional: add a line to the vault's agent instruction file telling the main session to prefer `spawn_agent` over its built-in subagents for background work. The built-in ones can also be turned off with `"subagents_enabled": false` in the agent CLI's config file.

## 21. Open questions and risks

To check on the work machine. None block building against the fake agent.

| # | Question | If the answer is no |
|---|---|---|
| 1 | Does `devin-fed` accept `--prompt-file`? | Use `task_delivery = "arg"`, then `"type"` |
| 2 | Does an agent started with an initial prompt stay interactive afterwards? | It should, per the docs. If not, use `"type"` |
| 3 | Does `/exit` typed into the session end it cleanly? | Change `exit_input`. `SIGTERM` is the backstop either way |
| 4 | Does the agent CLI pass its environment to stdio MCP servers? | Recursion guard falls back to the peer-process check |
| 5 | Does a second `devin-fed` in the same directory work normally alongside the main one (no session lock, no shared-state clash)? | This is the biggest risk. If sessions collide, try `--config` with a per-agent config path, or a git worktree per agent |
| 6 | What do a question prompt and a permission prompt look like on screen? | Needed to fill in `waiting_patterns` |
| 7 | Does the agent CLI draw correctly inside our frame (alternate screen, mouse, bracketed paste, wide glyphs)? | `vt100` covers the common sequences. Collect failures with `dump` and raw byte logs |
| 8 | Is there a workspace-trust or first-run prompt for a new session in the vault? | It shows as a waiting agent. Answer once by attaching |
| 9 | Is token use printed anywhere, or present in `--export` output? | Tokens stay "not available" |
| 10 | Does each agent session count against a seat, rate or credit limit? | Lower `max_agents` |

Other risks:

- **Idle timers that tick on screen** (an elapsed-seconds counter while waiting) would look like activity forever. If seen, add an `ignore_patterns` list whose matches are blanked before the Screen comparison.
- **`tui-term` maturity**: see section 16 for the fallback.
- **Many agents writing at once**: bounded channel per agent with backpressure on the reader thread, so a noisy agent cannot starve the UI.

## 22. References

- Model Context Protocol specification: <https://modelcontextprotocol.io/specification>. Transport and lifecycle sections for stdio servers.
- JSON-RPC 2.0 specification: <https://www.jsonrpc.org/specification>.
- ECMA-48, *Control Functions for Coded Character Sets* (the escape sequences a terminal understands): <https://ecma-international.org/publications-and-standards/standards/ecma-48/>.
- POSIX.1-2017, pseudo-terminals: `posix_openpt`, `grantpt`, `unlockpt`, `ptsname`. Linux: `pty(7)`, `ioctl_tty(2)` for `TIOCSWINSZ`, `proc(5)` for `/proc/<pid>/stat`.
- XDG Base Directory Specification: <https://specifications.freedesktop.org/basedir-spec/latest/>.
- Devin CLI command reference (global flags, `mcp` subcommands, `/exit`): <https://docs.devin.ai/cli/reference/commands.md>.
- Devin CLI subagents (foreground and background behaviour, what a subagent inherits): <https://docs.devin.ai/cli/subagents.md>.
- `tui-term`: <https://docs.rs/tui-term>. `rmcp`: <https://docs.rs/rmcp>. `ratatui`: <https://ratatui.rs>.
- Nord palette: <https://www.nordtheme.com/docs/colors-and-palettes>.
