# Tuning kevin for the real agent CLI

Kevin was built and tested against `fake-agent`. The real agent CLI only exists on the work machine, so a few settings can only be chosen there. This page goes through them in the order to do them. Plan about half an hour.

The config is read when kevin starts. After each change to `kevin.toml`, quit kevin (`q`) and start it again.

## Before you start

1. Run `kevin doctor` in the vault root. Each line should start with `ok` or `note`. A line that starts with `FAIL` says what to fix.
2. For the first day, record what the agents send to their terminals. Add this to `kevin.toml`:

   ```toml
   [debug]
   record_pty = true
   ```

   Each agent's raw output goes to `~/.kevin/pty/<date>-<name>.raw`, readable only by you. If something draws wrongly, that file is what shows why. Turn it off again afterwards: the files are not cleaned up.

## 1. Getting the task to the agent

`task_delivery` has three settings. Try them in this order.

| Setting | How kevin starts an agent |
|---|---|
| `prompt_file` (default) | `devin-fed <agent_args> --prompt-file ~/.kevin/tasks/<date>-<name>.md` |
| `arg` | `devin-fed <agent_args> -- "<the whole task text>"` |
| `type` | `devin-fed <agent_args>`, then kevin waits until the screen has held still for `task.type_after_quiet_secs` (1 second), pastes the task and presses Enter |

Start one small agent. If the CLI does not know `--prompt-file`, the row turns to `exited` within a second and the Last output box shows the CLI's own error. Change the setting and try again.

With whichever one works, check that the agent stays at its prompt after the first answer, and can be typed into when you attach. If it exits after one answer, use `type`.

## 2. The waiting patterns

This is the main job. Until it is done, an agent that asks you something shows `quiet`, not `needs input`.

### How kevin decides

Kevin cannot know that a program is waiting. It looks at the screen:

- When the screen has not changed for `waiting_after_secs` (3 seconds), kevin takes the last `waiting_scan_lines` (6) lines that are not empty and tries every pattern in `waiting_patterns` on each of them. If one matches, the agent is `needs input`.
- Any change of the text on the screen puts it back to `working`. A blinking cursor and a change of colour are not changes.
- When the screen has not changed for `quiet_after_secs` (20 seconds) and no pattern matches, the agent is `quiet`.

### Finding the patterns

1. Start an agent that will ask a question, with a task such as "Before you do anything, ask me which of two options I prefer." Start a second one that will need a permission, such as "Create a file named kevin-test.txt in the vault root."
2. When one is visibly waiting, run this in a shell:

   ```sh
   kevin dump <name>
   ```

   It prints the agent's screen as plain text. After it, on stderr, it prints what the patterns see:

   ```text
   --- demo: quiet, screen 160x43 ---
   The waiting patterns look at these lines (the last 6 that are not empty):
     | Do you want to create kevin-test.txt?
     | ❯ 1. Yes
     |   2. Yes, and don't ask again
     |   3. No
     | Esc to cancel
   No waiting patterns are set (status.waiting_patterns in the config). docs/TUNING.md says how to write them.
   ```

   The lines above are made up. Yours will show what the real CLI prints.
3. Pick the part of each prompt that is always there while the CLI waits and never there otherwise. The CLI's own fixed words are best: a footer such as `Esc to cancel`, the first choice of a menu, `(y/n)`. The question itself changes every time and is a poor choice.
4. Write one pattern for each shape of prompt:

   ```toml
   [status]
   waiting_patterns = [
     '^\s*❯ 1\. Yes',
     'Esc to cancel',
     '\(y/n\)',
   ]
   ```

   Use single quotes. In TOML they mean the text is taken as written, so a backslash is one backslash.
5. Restart kevin, get an agent to the same prompt, and run `kevin dump <name>` again. Each pattern now has a verdict:

   ```text
     matches   ^\s*❯ 1\. Yes
     no match  \(y/n\)
   ```

   The dashboard shows the row as `▲ needs input` and the matching line in yellow.

### Checking for false alarms

- Run `kevin dump` on an agent that is working, and on one that sits at its normal empty prompt after an answer. Every pattern should say `no match`. If a pattern matches the CLI's idle prompt, every idle agent will show `needs input`.
- **An old prompt can still be on the screen.** After you answer, the question may stay within the last six lines. If the agent then goes still for three seconds while it thinks, the pattern matches again and the row turns yellow though nothing is being asked. If you see that, do one of these:
  - match the part of the prompt that disappears once it is answered (the menu or the footer, not the question)
  - lower `waiting_scan_lines` to 2 or 3
  - raise `waiting_after_secs`
- If the CLI shows a moving spinner while it thinks, the screen keeps changing and the agent stays `working`. If it shows a still "thinking" line, the agent turns `quiet` after 20 seconds. Raise `quiet_after_secs` if that happens during normal work.

### What the patterns can use

The usual Rust regular-expression syntax, with one limit: `\w`, `\d`, `\s` and `(?i)` cover ASCII only, and there are no Unicode classes such as `\p{L}`. A character such as `❯` written into a pattern matches itself.

## 3. Finishing and closing

An agent is `done` when its findings file exists, was written after the agent started, and has not changed for `done_grace_secs` (5 seconds). It stays open until you press `x` on it. Kevin then closes it:

1. It types `close.exit_input` into the agent. The default is `/exit` and Enter.
2. If the process is still there after `exit_timeout_secs` (10), kevin sends `SIGTERM`.
3. If it is still there after `term_timeout_secs` (5), kevin sends `SIGKILL`.

To check that step 1 is enough, let one agent finish, press `x` on it, and read `~/.kevin/kevin.log`:

```text
agent demo: working -> done
agent demo: sending the exit input
agent demo: done -> closed
```

The last two lines should be a second or two apart. If they are ten seconds apart every time, `/exit` did not end the CLI and `SIGTERM` did. Change `exit_input` to what the CLI wants:

```toml
[close]
exit_input = "/quit\r"
```

`\r` is Enter. `\u0004` is `ctrl-d`.

Two more settings:

- An agent that writes its findings in several slow steps shows `done` before the last one. Raise `done_grace_secs`.
- `auto_close = true` closes an agent as soon as it is done, without `x`. Nothing can be typed into it after its findings then.

### The update before closing

A done agent that you gave more work is asked to bring its findings up to date when you press `x` (README, "Closing an agent"). Check it once: let an agent finish, attach, give it a small extra task, detach when it is through, press `x`, and read the log:

```text
agent demo: given more work after its findings
agent demo: asked to update its findings
agent demo: typing the wrap-up
agent demo: findings file is up to date
agent demo: sending the exit input
agent demo: done -> closed
```

Then read the findings file. It should cover the extra task. What can go wrong:

- **The line is typed but not sent.** It sits in the CLI's input box. Kevin pastes the line and then types Enter, the same way it delivers a task with `task_delivery = "type"`. Attach, press Enter yourself, and note it: the CLI may need a moment between the paste and the Enter.
- **The agent answers in the conversation and does not touch the file.** Kevin waits for the file to be saved again, for `wrap_up_timeout_secs` (300). Then the agent stays open and shows `findings not updated`. Say it more plainly in `wrap_up_input`. `{findings_path}` in it stands for the file:

  ```toml
  [close]
  wrap_up_input = "Rewrite the file {findings_path} now so that it also covers everything you did after you first wrote it. Do nothing else."
  ```

- **The line is never typed.** Kevin types it when the agent's screen has held still for a second (`task.type_after_quiet_secs`). The log then has `asked to update its findings` and no `typing the wrap-up`. If the CLI's idle screen keeps moving, a clock or an animation, it never holds still. Note what moves, and press `x` twice to close without the update.
- **The agent asks before it writes the file.** It shows as `needs input`. Attach and answer.
- `wrap_up_input = ""` turns the update off. `x` then closes a done agent at once.

## 4. Does it draw correctly

Attach to an agent and look at it next to the same CLI in a normal terminal.

- Borders, colours and wide characters should be the same.
- The cursor should be where you type.
- Drag the pane's edge. The agent should redraw to the new size.
- Find out which key the CLI takes for a new line in its input box. `alt-enter` and `ctrl-j` reach it unchanged. `shift-enter` reaches it as a plain Enter.

If something is wrong:

- `kevin dump <name>` shows what kevin believes is on the screen. If that text is right and the picture is wrong, the fault is in how kevin paints. If the text is wrong, the terminal parser did not understand something the CLI sent.
- Start kevin with `KEVIN_LOG=debug kevin`. The log then lists every terminal sequence the parser did not handle, as `unhandled terminal sequence: …`.
- Keep the `.raw` file from `~/.kevin/pty/`. With it the problem can be replayed without the CLI.

## 5. Things to see once

| What to check | How | If it goes wrong |
|---|---|---|
| A second session in the same folder | Start one agent while your main session runs in the vault. Both should work normally | This is the largest open risk. Try a separate config for agents through `agent_args` |
| A first-run or trust prompt | The first agent in a folder may sit at a prompt before it reads its task | It shows as `quiet` or `needs input`. Attach and answer once |
| Agents cannot start agents | In an attached agent, ask which kevin tools it has. It should have none | The manager also refuses `spawn`, `send` and `close` from any process an agent started, so this holds either way |
| The agent's permission prompts | With `agent_args = []` agents ask before risky actions | Choose a mode with `agent_args`, for example `["--permission-mode", "accept-edits"]` |
| Seat, rate or credit limits | Start several agents | Lower `max_agents` (default 8) |

## 6. The telemetry numbers

- **Output rate** counts the line ends in what the agent sends to its terminal. A full-screen CLI may send few, so the graph reads flat, or many while it redraws, so the graph is noisy. Watch the telemetry view (`t`) while an agent works. If the graph does not follow what the agent is doing, the count can be changed to "screen rows changed". It is made in one place, the `newlines` counter in `src/manager/screen.rs`.
- **CPU and memory** are for the agent's process and everything it starts, on this machine. The model's thinking happens on a server, so a thinking agent sits near zero. A jump means it ran something heavy locally. CPU is in percent of one core.
- **Tokens** come from the agent CLI's export file, once `export_args` is set under `[usage]` (README, "Token counts"). The format was read from a sample file with its numbers blanked out, so compare once before trusting what kevin shows:
  1. **The file appears.** Start an agent, and after its first turn run `ls -l ~/.kevin/usage/`. A file named `<date>-<agent>.json` should be there. If the CLI refuses the arguments, the agent ends at once and its last screen says why.
  2. **The totals match the CLI's own.** Let an agent finish, attach to it and ask the CLI for its own figures (its documentation lists `/session-stats` and `/usage`). Compare tokens and ACUs with "this agent" on the dashboard. Asking adds no model call, so the numbers should be the same.
  3. **`committed_acu_cost` is the cost of one step.** Kevin adds that number up over the steps. If the CLI writes a running total there instead, kevin's ACU figure is far too high, and the comparison in 2 shows it.
  4. **Input tokens include the cached ones.** The format says so, and kevin shows "cached" as a share of the input. If the cached figure comes out larger than the input, the CLI counts them apart.
  5. **Subagents.** If an agent starts subagents of its own, kevin counts their conversations in when the file holds them. Compare once for such an agent too.
  6. **When the numbers move.** The file is written after a turn. Watch whether a long task counts as one turn, in which case the numbers arrive at its end, or as many.
  7. **The day's total.** "all agents today" is the agents kevin started. Compare it once with what the account's usage page says for the day: the difference is what the main session used.
