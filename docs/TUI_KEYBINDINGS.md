# TUI and session keybindings

Dependency-linked cards carry a shared colored mark. Their second line shows
the stage (for example, `2/3`). Cards with unfinished direct prerequisites
show a separate `Needs 2` line. The selected task's sidebar names its direct
prerequisites and dependents. These cues do not change lane status or prevent a
task from starting.

## Agentboard board

### Navigation

| Key | Action |
|-----|--------|
| `h`/`l` or `←`/`→` | Move between columns |
| `j` or `↓`/`↑` | Move between tasks (`k` sends a task to Keep) |
| `Tab`/`Shift+Tab` | Cycle columns |
| `[`/`]` | Scroll live preview |

### Task actions

| Key | Action |
|-----|--------|
| `Enter` | Start (backlog) / Attach or auto-resume (running/blocked/review/done/keep) |
| `s` | Start selected backlog task now or retry a failed scheduled start |
| `t` | Schedule or reschedule the selected backlog task |
| `e` | Edit backlog task (title, description, working directory) |
| `m` | Send a message to an agent (running/blocked) |
| `p` | Open the quick prompts palette |
| `K` | Kill a running task (with confirmation) |
| `D` | Advance: Blocked → Review → Done (or Running → Done) |
| `R` | Restart a blocked/review/done/keep task; detected agent work moves it to Running |
| `k` | Send the selected task to the Keep lane |
| `v` / `L` | Configure visible lanes and their order |
| `V` | Reveal all lanes hidden by configuration for this session |
| `x` | Delete a task (confirms first if it has unmerged commits or uncommitted files) |

After confirmation, Agentboard stops a running session, then removes the task
from the board. Worktree and branch cleanup continues in the background. If
cleanup fails, the board shows an error and retains the cleanup job for another
attempt when the board starts again. A normal board exit waits for queued
cleanup to finish.

The **Keep** lane is a parked column for unfinished work that is neither
blocked nor done — for example a sketch of an idea worth revisiting later. It
is hidden by default. Press `v` to configure lane visibility and order, or `V`
to reveal every lane for the current session. Press `k` to send the selected
task there from any other lane. Keep sorts like Done (most recently updated
first), and a kept task can be revealed and resumed later with `Enter` or
restarted with `R`.

### General

| Key | Action |
|-----|--------|
| `n` | Create a new task |
| `r` | Refresh the task list |
| `f` | Cycle the working-directory filter |
| `F` | Clear the working-directory filter |
| `?` | Show the help overlay |
| `q`/`Esc` | Quit |

When creating or editing a backlog task, `Tab`/arrow keys navigate through the fields and the
optional Meta task toggle. Press `Enter` or `Space` when the toggle is focused
to activate it. Meta tasks add Agentboard board/task-management context. Their
Working directory defaults to a generated Agentboard meta-workspace but remains
editable; a Git directory still uses a task worktree.

Creating and editing use the same form keys: `Enter` advances from a single-line
field, adds a newline in Details, and saves when the form itself is focused.
`Esc` or `Ctrl+S` saves from any field. `Tab` and arrow keys move between fields.

## Scheduled starts

Press `t` on a backlog task or use the **Schedule start** field in the create or
edit form. To clear it from the form, focus the field and press `F4`, then save. Press `F1`, `F2`, or `F3` for 30 minutes, 2 hours, or tomorrow at 09:00.
For a custom time, enter a local date and time such as `2027-02-15 09:00` or
an ISO timestamp with an offset. The preview shows the resolved time, agent,
and execution profile. In the scheduling dialog, press `Enter` to save,
`F4` to clear the schedule, or `Esc` to cancel.

Scheduled tasks remain in Backlog until they start in a detached tmux session.
The task details show launch failures so you can retry them with `s` or
reschedule with `t`. See [Scheduled starts in the CLI](CLI.md#scheduled-starts)
for background scheduler behavior.

## Attached agent sessions

Agent sessions run inside tmux. The tmux prefix is `Ctrl+b`; press the keys
sequentially, not simultaneously:

| Key sequence | Action |
|--------------|--------|
| `Ctrl+b`, then `d` | Detach from the session and return to the board |
| `Ctrl+b`, then `[` | Enter tmux copy mode to navigate and inspect session output |

Each task session has two tmux windows: `agent` (window `0`) and `shell`
(window `1`), both rooted in the task worktree. Use `Ctrl+b`, then `0` or `n`
to view the agent, and `Ctrl+b`, then `1` or `p` to view the shell. The
mnemonic shortcuts `Ctrl+b`, then `a` (agent) or `s` (shell) do the same.

The selected task's sidepane shows whether its tmux session is open, how many
windows it has, and the command in each of the first three windows. For a
shell window, the sidepane shows the start of a running child command (for
example `cargo test --workspace`) when available; an idle shell shows `bash`.
The count includes any extra windows you create. A window with split panes
lists the distinct pane commands together.

Press `q` or `Esc` to leave copy mode.

## Quick prompts

Press `p` on a running or blocked task to open the prompt palette, then press
a key to send instantly:

| Key | Prompt | What it does |
|-----|--------|--------------|
| `1` | Review | Review changes, use REVIEW/REVIEW.md if present, fix issues |
| `2` | Commit, push & PR | Commit, choose branch name, push, create/update PR |
| `3` | Run tests | Run test suite, fix failures, write missing tests |
| `4` | Lint & format | Run linter/formatter, fix warnings |
| `5` | Explain changes | Summarize all changes, files, decisions, trade-offs |
| `6` | Continue | Pick up where the agent left off |
| `7` | Commit only | Stage and commit without pushing |
| `8` | Undo last change | Revert last commit or restore uncommitted files |

Sending a prompt to a blocked task moves it back to running.
