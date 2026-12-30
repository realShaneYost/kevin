# kevin

`kevin` runs in its own terminal pane and looks after background coding-agent sessions. It starts each agent CLI as a separate process in a pseudo-terminal that it owns, shows them all in a dashboard, lets you attach to one to answer a question, and closes them when they are done.

Your main agent session talks to it through three MCP tools: `spawn_agent`, `list_agents` and `get_result`. Results come back as markdown findings files in your notes vault.

- One binary, built with cargo alone.
- **No network.** Kevin talks over one Unix socket on this machine and makes no network calls. See [No network](#no-network) for how that is enforced and how to check it yourself.
- Linux (including WSL2) and macOS.

The design is in [docs/DESIGN.md](docs/DESIGN.md). Pictures of the three views are in [docs/mockups/](docs/mockups/).

## Build

You need a Rust toolchain, 1.95 or newer (`rustup update stable`). Nothing else.

```sh
git clone <the repository URL> kevin
cd kevin
cargo build --release --locked
```

This builds two programs in `target/release/`:

- `kevin`
- `fake-agent`, a stand-in for a real agent CLI. It is what kevin is tested against.

The first build downloads the crates listed in `Cargo.lock` from crates.io. That is cargo, at build time. `--locked` makes cargo use exactly the versions that were reviewed.

## Quick start, with the fake agent

This works on any machine, with no agent CLI installed. Use two terminal panes, both in the repository directory. The pane for kevin must be at least 100 columns by 28 rows.

**Pane 1**, the manager:

```sh
./target/release/kevin --config kevin.dev.toml
```

You see the dashboard with "No agents yet."

**Pane 2**, any shell:

```sh
./target/release/kevin spawn --name demo "Check the UART notes. script: work:4,ask:Which one?,work:3,finish"
```

Then, in pane 1:

1. A row `demo` appears and shows `working`.
2. After a few seconds it turns yellow: `▲ needs input`. The Last output box shows its question.
3. Press `enter`. The agent's own screen fills the pane. Type an answer and press Enter.
4. Press `ctrl-]`. You are back on the dashboard and the agent carries on.
5. It writes its findings file and shows `done`. Press `f` to read the findings. The agent stays open at its prompt.
6. Press `x` to close it. Its row stays until you press `d`.
7. Press `t` for the telemetry view, `esc` to come back, `q` to quit.

`kevin.dev.toml` points kevin at the fake agent. Started without a config file, kevin looks for `devin-fed`, and says so on its bottom line if it is not installed.

The Telemetry box shows a cost in ACUs, token counts and a model name. With the fake agent they are made up: `kevin.dev.toml` asks it for an export file, the way [Token counts](#token-counts) describes for a real agent CLI.

The text after `script:` is for the fake agent only. It tells it what to act out:

| Step | What the fake agent does |
|---|---|
| `work:<secs>` | prints a line every half second |
| `ask:<text>` | prints the text and `? waiting for input`, then waits for a line |
| `finish` | writes the findings file, then sits at its prompt |
| `crash:<code>` | exits at once with that code |
| `heavy:<secs>` | starts a child that keeps one core busy and holds 64 MB of memory |
| `spinner:<secs>` | redraws one cell ten times a second and prints nothing else |
| `silent:<secs>` | does nothing |
| `keys:<secs>` | prints every byte it receives, as hex |
| `paint` | prints colours, text attributes and wide characters |
| `detach:<secs>` | starts a child in a session of its own that sleeps that long |
| `deaf` | ignores `/exit`, `SIGTERM` and `SIGHUP` from then on |
| `forgetful` | leaves its findings file alone when asked to update it |

At its prompt after the script, the fake agent takes a line `script: <steps>` as more steps to act out. A line that asks it to update its findings file adds what was typed since to that file.

## Keys

| Where | Key | What it does |
|---|---|---|
| Dashboard | `↑` `↓` or `k` `j` | select an agent |
| Dashboard | `enter` | attach to the selected agent |
| Dashboard | `1` to `9` | attach to the agent with that number |
| Dashboard | `t` | telemetry view |
| Dashboard | `n` | new agent, from a one-line task |
| Dashboard | `x` | close the selected agent (asks first if it has not finished). See [Closing an agent](#closing-an-agent) |
| Dashboard | `d` | remove a finished agent's row |
| Dashboard | `f` | read the selected agent's findings file |
| Dashboard | `q` or `ctrl-c` | quit (asks first if agents are running) |
| Attached | `ctrl-]` | back to the dashboard |
| Attached | `ctrl-]` `ctrl-]` | type a `ctrl-]` into the agent |
| Attached | anything else | goes to the agent |
| Telemetry | `↑` `↓` | select a row |
| Telemetry | `enter` | attach |
| Telemetry | `s` | change the order: waiting, state, name, cpu |
| Telemetry | `w` | change the time the charts cover: 10 minutes, 1 hour, since start |
| Telemetry | `esc` | back to the dashboard |

While attached, kevin keeps only the detach key for itself. `ctrl-c`, `esc`, `ctrl-n` and the rest belong to the agent. To switch agents, press `ctrl-]` and then the other agent's number.

A finished agent can be attached too. Its last screen is shown, and nothing you type goes anywhere.

## Commands

```text
kevin                    start the manager in this terminal
kevin mcp                run as the MCP server the agent CLI starts
kevin spawn [--name N] [--claim PATH]... <task...>
kevin list [--json]
kevin result <name>
kevin close <name>
kevin send <name> <text> type text into an agent's terminal
kevin dump <name>        print an agent's screen as plain text
kevin doctor             check the setup
```

`spawn`, `list`, `result`, `close` and `send` use the same socket as the MCP tools. If MCP is ever unavailable, the main session can run them as shell commands.

`--config <path>` comes before the command: `kevin --config ~/notes/kevin.toml list`.

## Setting up on the work machine

1. Clone and build as above. Put `kevin` on your `PATH`, for example `install -m 755 target/release/kevin ~/.local/bin/`.
2. Copy [kevin.work.toml](kevin.work.toml) to the vault root as `kevin.toml`. It names `devin-fed`, turns [token counts](#token-counts) on, and leaves done agents open. Set `launch_dir` in it if kevin will not always be started from the vault root.

   Every other key has a default. [kevin.example.toml](kevin.example.toml) lists them all.
3. Run `kevin doctor` in the vault root. It checks the config, that `agent_cmd` is on `PATH`, that the findings directory can be written, and that kevin can open a pseudo-terminal and read the process table on this machine. It changes nothing.
4. Register the MCP server, from the vault root: `devin-fed mcp add kevin -- kevin mcp`. Start the main session from that same folder.
5. Split a pane and run `kevin` there, from the vault root.
6. Start a new main session and ask it to "use the list agents tool". It should report no agents. The dashboard's bottom line changes to `● mcp shim up`.
7. Ask it to start a small agent, such as "read today's journal entry and write a two-line summary as your findings". Watch the row appear. Attach to it. Detach.
8. Fill in the waiting patterns, so that an agent that asks a question shows as `needs input`. [docs/TUNING.md](docs/TUNING.md) walks through it, along with the other things to check on the first day.

Kevin does not choose the agents' permission mode. `agent_args` in the config is passed to every agent, and it is empty by default, so agents ask before risky actions and show up as needing input.

### Updating

1. In the repository: `git pull`, then `cargo build --release --locked`.
2. Quit kevin with `q`. Its agents are closed with it.
3. Install the new binary over the old one, for example `install -m 755 target/release/kevin ~/.local/bin/`.
4. Bring the `kevin.toml` in use up to date from [kevin.work.toml](kevin.work.toml). Do not replace it: keep what was set on this machine, which is `launch_dir`, `waiting_patterns`, `agent_args` and any key the work file does not have. Add the lines it lacks, and change the ones that differ.
5. Run `kevin doctor` from the vault root. With the work file's settings its `token counts` line says `on`.
6. Start kevin again. The main session can stay as it is.

## Configuration

Kevin uses the first file it finds: `--config <path>`, then `./kevin.toml`, then `~/.config/kevin/config.toml`. Without one it uses the defaults. [kevin.example.toml](kevin.example.toml) has every key with its default and a short note.

Patterns in `status.waiting_patterns` are regular expressions in the usual Rust syntax, with one limit: `\w`, `\d`, `\s` and case-insensitive matching cover ASCII only, and there are no Unicode classes such as `\p{L}`.

## What the states mean

| Glyph | State | Meaning |
|---|---|---|
| `·` | starting | started, no output yet |
| `●` | working | its screen is changing |
| `◌` | quiet | its screen has not changed for `quiet_after_secs` |
| `▲` | needs input | its screen is still and a waiting pattern matches |
| `✓` | done | its findings file is finished |
| `✓` | closed | done, and its process has ended |
| `✗` | exited | its process ended without finished findings |
| `✗` | failed | it could not be started |

The Agents list shows the agents that wait on you first, then the rest. In both groups the newest agent is on top. An agent's number never changes, so `1` to `9` always attach to the same one.

Without token counts, the Telemetry box shows the selected agent's output rate as bars: the lines it printed per minute, over the last ten minutes. With them it shows what the agent used, and what all agents used today and this month. [Token counts](#token-counts) has the details. CPU and memory are for the agent's process and everything it starts on this machine.

## Closing an agent

An agent that has written its findings is `done`, and stays open at its prompt. Its findings can be read at once. In the Agents list it reads `done` while it is open and `closed` once it has left. To give it more work, attach, type, and detach. The Task box then says `more work since its findings`, because the findings file does not know about that work.

`x` closes the selected agent:

- **A done agent that got no more work** is asked to leave: kevin types `/exit` into it.
- **A done agent that got more work** is first asked to bring its findings up to date. Kevin types one line into it, `close.wrap_up_input`, which names the findings file. If the agent is still busy, kevin waits until its screen has come to rest before it types. When the file has been saved again, kevin types `/exit`. The Task box says `updating its findings` in the meantime. `x` a second time does not wait and closes it at once.
- **An agent that is not done** is stopped with a signal, after kevin has asked whether you mean it.

A line you type that starts with `/`, such as `/usage`, is a command of the agent CLI's own and does not count as more work. Neither does an empty line.

If the findings file is not saved again within `wrap_up_timeout_secs` (five minutes), the agent stays open and the Task box says `findings not updated`. Attach to see why. `x` then closes it without asking again.

A done agent that was given more work can stop at a question, like any agent. It shows as `needs input` until it is answered. Kevin does not type its line into a question.

Quitting kevin closes every agent and does not ask for findings to be updated. The quit dialog says so when it matters.

To have agents closed as soon as their findings are written, the way earlier versions did:

```toml
[close]
auto_close = true
```

## Token counts

Kevin sees an agent's terminal and nothing else, so it cannot count tokens itself. The counts come from the agent CLI, if it can write an export file: its conversation, step by step, in the Agent Trajectory Interchange Format, with what each call of the model used. `devin-fed --export <file>` writes one after each turn. To turn the counts on:

```toml
[usage]
export_args = ["--export", "{file}"]
```

[kevin.work.toml](kevin.work.toml) has this block already.

Kevin then starts every agent with these arguments, with `{file}` replaced by a path under `~/.kevin/usage/`. Every two seconds (`status.sample_secs`) it looks whether the file has changed, and reads from it:

- the model's name, and the reasoning effort when the file states one
- input tokens, how many of them came from the cache, and output tokens
- the cost in ACUs, added up from the `committed_acu_cost` of each step
- how often the model was called, and how many tool calls it made

If the agent started subagents of its own and the file holds their conversations, what they used is counted in.

With token counts on, the dashboard's Telemetry box is about what was used:

```text
last output   waiting on you      this agent                     all agents today   this month
3:10 ago      3:10                1.82 ACUs                      14.2 ACUs          212 ACUs
              ▲ needs an answer   for 2.4M tokens · 88% cached   for 31.0M tokens   for 1.2B tokens
cpu 3% · mem 212 MB · output 0 lines/min · model atlas-2 · effort high         t full telemetry
```

- **this agent** is the selected agent: its cost, and the tokens that cost was for. "Cached" is the share of its input that came from the cache.
- **all agents today** and **this month** add up every agent kevin started, on this machine, by calendar day and month: the ones that have ended and the ones still running. They are still there after kevin is started again, and they show with no agent in the list.

In a narrow pane the columns that have no room go to the last line (`today 14.2 ACUs`), and the smaller figures make way. The telemetry view has a tokens column, a chart of the running total, and the cost, model and number of model calls in its row of facts. An agent's figures stay after it has ended.

The totals come from `~/.kevin/spent.jsonl`. When an agent ends, kevin adds one line to it: the day, the agent's name, the model, ACUs, tokens and the number of model calls. It holds no text of any conversation. Deleting the file starts the totals again.

Things to know:

- **The numbers move when the CLI writes the file**, which is after a turn, not during one. Until an agent's first turn is over, the views say "not available yet". An agent started without `export_args` says "not set up".
- **The export file holds the whole conversation.** Kevin reads the figures above out of it and skips the rest: the text is never kept, shown or logged. The file is in a directory only your user can open, and kevin removes it when the agent has ended. `keep_files = true` under `[usage]` keeps it.
- **The totals go into the log** when an agent ends, as one line: `agent <name> used: model …, … input tokens (… from the cache), … output tokens, … ACUs, … model calls, … tool calls`.
- **Kevin counts its own agents only.** What your main session uses is not in these figures, so the totals are lower than what the account was charged. They are what the background agents cost.
- **An agent that was running when kevin was killed** is not in the totals. One that ends, or is closed when kevin quits, is.
- The format was read from a sample file with its numbers blanked out. [docs/TUNING.md](docs/TUNING.md) section 6 lists what to compare against the CLI's own figures before trusting the numbers.

## Files kevin writes

| Path | What |
|---|---|
| `~/.kevin/kevin.sock` | the Unix socket. Only your user can open it |
| `~/.kevin/kevin.log` | the log |
| `~/.kevin/tasks/` | the task text given to each agent |
| `~/.kevin/pty/` | each agent's raw terminal output, only with `debug.record_pty = true` |
| `~/.kevin/usage/` | each running agent's export file, only with `usage.export_args`. The agent CLI writes it, and kevin removes it when the agent has ended |
| `~/.kevin/spent.jsonl` | one line of numbers for each agent that has ended, only with `usage.export_args`. The day's and the month's totals are added up from it |
| `<launch_dir>/agents/findings/` | created if missing. The agents write their findings files here |

`KEVIN_HOME` moves `~/.kevin`. `KEVIN_SOCKET` moves the socket alone.

## No network

Kevin must not send anything anywhere, so this is enforced in several ways.

- **Kevin's own code cannot contain network code.** The crate forbids `unsafe`, so it cannot call the system's socket functions directly, and a clippy rule in `clippy.toml` bans the standard library's network types.
- **No dependency is a network client.** All 83 crates that are compiled in were searched for network code. The list is in `tools/reviewed-crates.txt`, and `python3 tools/dep_check.py --offline` fails if the compiled set ever differs from it. Without `--offline` the script also asks crates.io and the OSV advisory database about each crate. That is the only thing in this repository that uses the network, it runs only when you run it, and kevin never does.
- **The built programs are inspected.** A test lists the system functions `kevin` and `fake-agent` can call, and fails if one of them looks up a host name. On macOS it also fails on the functions that send datagrams.
- **Every test runs with the network forbidden.** On macOS each kevin process in the tests runs under `sandbox-exec` with a profile that denies the network. On Linux a test runs kevin under `strace` and fails on any socket that is not a Unix socket. It needs `strace` (`sudo apt install strace`) and fails with that message when it is missing. `KEVIN_NO_STRACE=1` skips it, which leaves the rule unchecked on that machine.

To check the real thing yourself in WSL:

```sh
strace -f -e trace=network -o kevin.trace kevin
```

Use kevin for a while, quit, then:

```sh
grep 'socket(' kevin.trace | grep -v AF_UNIX
```

With the fake agent this prints nothing. With a real agent CLI it prints the agent's own connections, because `-f` follows the processes kevin starts. Each line begins with a process id, and the manager's own id is the first one in the file:

```sh
manager=$(head -1 kevin.trace | cut -d' ' -f1)
grep "^$manager " kevin.trace | grep 'socket(' | grep -v AF_UNIX
```

That prints nothing, whatever the agents do. A quicker look on either system, while kevin runs: `lsof -a -i -p $(pgrep -o -x kevin)` lists the manager's internet sockets, and lists none.

The "telemetry" view is a display on this machine. The numbers come from the local process table and from the export files the agent CLI writes on this machine. They are drawn. With token counts on, what each agent used is also kept in `~/.kevin/spent.jsonl`, on this machine. Nothing is sent anywhere.

## Tests

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The tests start real managers and real fake agents in temporary directories, including the terminal UI inside a pseudo-terminal the test owns. The lifecycle tests check after each close and each shutdown that no process is left behind.

The pictures of the three views in `tests/golden/` are plain text. After a deliberate change to a layout, rewrite them with `KEVIN_UPDATE_GOLDEN=1 cargo test --test render` and read the diff.

## Not in this version

- **Scrolling back** in the attached view. The agent CLI's own scrolling works as usual.
- **A report of past agents.** `~/.kevin/spent.jsonl` has what each agent used, and the dashboard adds it up by day and month. Nothing turns it into a report.
- **Locking of notes.** `--claim` only warns when two agents name the same path.
- **Running without its pane.** Closing kevin's pane closes its agents.
- **Keys from the newer keyboard protocols.** `shift-enter` reaches the agent as a plain Enter. `alt-enter` and `ctrl-j` pass through as they are.
- **The mouse** is not passed to agents. Selecting text with your terminal's own mouse selection works in every view.

## When something is wrong

| What you see | What to do |
|---|---|
| `kevin is not running` | Start `kevin` in a pane. Clients find it through `~/.kevin/kevin.sock` |
| `agent_cmd "…" was not found on PATH` | The message names the config the manager runs on. Usually the manager was started without `--config`, or from another directory than the one with `kevin.toml` |
| `kevin: pane too small` | Make the pane at least 100 by 28 |
| The background is a plain or brownish grey, not Nord's blue-grey | Kevin is sending the 256 standard colours, which have no blue-grey. The `colours` line of `kevin doctor` says why. Set `truecolor = "always"` under `[ui]`. Inside tmux, tmux must also be told that the terminal around it takes 24-bit colour: `set -as terminal-features ",xterm-256color:RGB"` in `~/.tmux.conf` |
| A done agent does not close | That is the default now: [Closing an agent](#closing-an-agent). Press `x`, or set `auto_close = true` |
| The Task box says `findings not updated` | The agent was asked to update its findings before closing and did not save the file in time. Attach to see what it did. `x` closes it without asking again |
| Tokens say `not set up` | Token counts are off: [Token counts](#token-counts). The `token counts` line of `kevin doctor` says so too |
| Tokens stay at `not available yet` | The agent CLI has not written its export file, or kevin cannot read it. `ls -l ~/.kevin/usage/` while the agent runs shows whether the file is there. If it is, `~/.kevin/kevin.log` says why it could not be read |
| Every agent ends at once after `export_args` was set | The agent CLI does not know those arguments. Attach to the ended agent to read what it printed |
| An agent that asks a question shows `quiet` | The waiting patterns are not filled in yet: [docs/TUNING.md](docs/TUNING.md) |
| An agent's screen looks wrong when attached | Turn on `debug.record_pty`, repeat it, and keep the file from `~/.kevin/pty/`. `kevin dump <name>` shows what kevin thinks is on the screen |
| Anything else | `~/.kevin/kevin.log`, and `kevin doctor` |

## License

MIT. See [LICENSE](LICENSE).
