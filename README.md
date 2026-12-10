# agentboard (`ab`)

Agentboard turns scattered terminal sessions into a task-based workflow. It
connects each agent session to a task and gives you one board to see what is
queued, running, blocked, or done. From the board, you can start, attach to,
resume, or message tasks.

Each task gets its own Git worktree and tmux session, so you can work on several
tasks without losing track of which terminal belongs to what.

## Setup

You need:

- `git`, `tmux`, and a current Rust toolchain
- A supported agent CLI: `kiro-cli`, `codex`, GitHub Copilot CLI (`copilot`), or `pi`
- The selected agent CLI authenticated and available on `PATH`

Install Agentboard from a checkout:

```bash
cargo install --path .
```

Create and validate your user configuration:

```bash
ab config init
ab config check
```

This creates `~/.config/agentboard/config.toml` on Linux, using `kiro-cli` and
the approval-based `interactive` profile by default. Edit `agent` if you want
to use `codex`, `copilot`, or `pi`. See [Configuration](docs/CONFIGURATION.md) for all options and
the complete generated file.

## Use the board

Run Agentboard from the repository you want to work on:

```bash
ab board
```

Press `n` to create a task and `Enter` to start it. Agentboard creates the
worktree, starts the agent, and shows its live progress. Tasks move through
Backlog, Running, Blocked, Review, and Done; select a task and press `Enter` to start,
attach, or resume it as appropriate. There is also a hidden **Keep** lane for
unfinished work that is neither blocked nor done — a sketch of an idea worth
revisiting later. Press `k` to send the selected task to Keep, and `v` to
configure which lanes are visible and their order. When entering a session you start in the
agent window. Each task also has a shell window rooted in the same worktree:
switch with `Ctrl+b s` (or `Ctrl+b 1`/`p`) and return to the agent with
`Ctrl+b a` (or `Ctrl+b 0`/`n`). You can scroll with `Ctrl+b [` and leave the
scroll mode with `Esc`. Switch from the session back to the board with
`Ctrl+b d`.

Open additional shells with tmux's new-window and split-pane shortcuts. When
you reopen an interrupted task, Agentboard recreates its open CLI windows and
panes and restores each shell's command history. Bash, Zsh, and Fish are
supported. See [Session restoration](docs/SESSION_RESTORATION.md#cli-terminals)
for details.

Link existing tasks with `ab depends add <task> <prerequisite>`. Related tasks
share a colored mark on the board, and their cards show a stage such as `2/3`
plus any unfinished prerequisites. Parallel tasks share a stage. Dependencies
are advisory: they do not prevent manual or scheduled starts. Inspect links
with `ab depends list <task>` or `ab show <task>`, and remove a link with
`ab depends remove <task> <prerequisite>`.

For tasks that manage the Agentboard board or its tasks, enable `Meta task` in
the New Task form. See [Meta tasks](docs/META_TASKS.md).

Every Agentboard agent session also has the `agentboard-board` skill available.
Ask a project agent to inspect or create board tasks in the normal conversation;
the skill gives it the `ab` CLI workflow without changing its working directory.
Opening `ab board` installs the skill for Kiro, Codex, and Copilot. Agentboard
also checks the selected CLI's skill when it starts or resumes a task through
the CLI. Existing live agent processes may need to be restarted to discover a
newly installed skill.

Every task has an editable working directory: Git directories run in an
isolated worktree, while other directories are used directly.

Essential controls:

| Key | Action |
|-----|--------|
| `n` | Create a task |
| `Enter` | Start, attach to, or resume the selected task |
| `D` | Advance Blocked → Review → Done |
| `p` | Send a quick prompt |
| `k` | Send the selected task to the Keep lane |
| `v` / `L` | Configure visible lanes and their order |
| `V` | Reveal all configured lanes for the current session |
| `x` | Delete the selected task (confirm if it has unmerged or uncommitted work) |
| `?` | Show board help |
| `q` / `Esc` | Quit the board or exit scroll mode in the session |
| `Ctrl+b`, then `d` | Detach from an agent session and return to the board |
| `Ctrl+b`, then `[` | Navigate and scroll inside an agent session |

See the
[complete TUI keybinding reference](docs/TUI_KEYBINDINGS.md) for task actions,
navigation, and quick prompts.

Deleting a task stops its session first, then removes it from the board while
worktree and branch cleanup runs in the background. Failed cleanup is retained
and retried the next time the board starts.

## Choose an agent, model, or mode

The configuration file defines the defaults. Override them for one invocation
when needed:

```bash
ab --agent codex board
ab --agent codex --model gpt-5.6-luna board
ab --agent copilot board
ab --agent pi board
ab --yolo board
```

The default `interactive` profile retains the agent CLI's normal approvals and
sandboxing. `--yolo` selects the `unattended` profile, which may disable those
protections. A Git worktree is not a security boundary; use unattended mode
only with agents, repositories, and credentials you trust.

## More documentation

- [Configuration](docs/CONFIGURATION.md) — agents, models, profiles, and CLI arguments
- [CLI reference](docs/CLI.md) — commands for scripts and non-TUI use
- [Meta tasks](docs/META_TASKS.md) — board/task-management tasks and their agent context
- [Worktree setup](docs/WORKTREE_SETUP.md) — repository and machine-specific setup
- [TUI keybindings](docs/TUI_KEYBINDINGS.md) — all board and session controls
- [Session restoration](docs/SESSION_RESTORATION.md) — experimental and not well tested
- [Contributing](CONTRIBUTING.md) — development checks and pull requests

## Local data and support

Task metadata is stored in `~/.agentboard/agentboard.db`; session logs are
stored under each worktree in `.agentboard/session.log`. These files can
contain prompts, source code, and other sensitive data.

Agentboard sends no telemetry itself, but the agent CLI you select may
communicate with its own service.

This project is provided without a support or response-time commitment.
