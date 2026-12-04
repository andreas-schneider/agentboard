# Configuration

Agentboard works with embedded defaults, but a user configuration makes the
selected agent and safety profile explicit. Create it with:

```bash
ab config init
ab config show
ab config check
```

The file is stored in the platform's standard user configuration directory:
`~/.config/agentboard/config.toml` on Linux. `init` does not overwrite an
existing file.

## Complete configuration

`ab config init` generates this file, so you do not need to copy it manually:

```toml
# Agentboard configuration
# This file is user-owned and is never read from a repository.
agent = "kiro-cli"
profile = "interactive"

# Board lanes are shown in this order. Omit a lane to hide it.
# Hidden tasks remain stored; use `v` in the board to configure lanes.
# [board]
# lanes = ["Backlog", "Running", "Blocked", "Review", "Done"]

[agents.kiro-cli]
program = "kiro-cli"

[agents.codex]
program = "codex"
# model = "gpt-5.6-luna"

[agents.copilot]
program = "copilot"
# model = "auto"

[agents.pi]
program = "pi"

# The prompt is appended automatically. These are complete argument lists.
[profiles.interactive.kiro-cli]
args = ["chat"]
resume_args = ["chat", "--resume"]

[profiles.interactive.codex]
args = ["--cd", ".", "--ask-for-approval", "on-request", "--sandbox", "workspace-write"]
resume_args = ["resume", "--last"]

[profiles.interactive.copilot]
args = ["-C", ".", "--interactive"]
resume_args = ["-C", ".", "--continue"]

[profiles.interactive.pi]
args = []
resume_args = ["--continue"]

# Use "unattended" only when you explicitly trust the agent and repository.
[profiles.unattended.kiro-cli]
args = ["chat", "--trust-all-tools"]
resume_args = ["chat", "--trust-all-tools", "--resume"]

[profiles.unattended.codex]
args = ["--cd", ".", "--ask-for-approval", "never", "--sandbox", "danger-full-access"]
resume_args = ["resume", "--last"]

[profiles.unattended.copilot]
# Add "--autopilot" to both lists to let Copilot continue until it completes the task.
# Keep it opt-in: --no-ask-user only suppresses clarifying questions.
args = ["-C", ".", "--allow-all", "--no-ask-user", "--interactive"]
resume_args = ["-C", ".", "--allow-all", "--no-ask-user", "--continue"]

[profiles.unattended.pi]
args = ["--approve"]
resume_args = ["--approve", "--continue"]
```

`agent` and `profile` select the defaults. Each `[agents.<name>]` entry defines
the executable and optional model. Each `[profiles.<profile>.<agent>]` entry
defines the complete arguments for starting and resuming that agent. The task
prompt is appended automatically; arguments are passed as individual values,
not as a shell command.

### Board lanes

The optional `[board]` section controls which built-in lanes are visible and
their order. Supported lanes are `Backlog`, `Running`, `Blocked`, `Review`,
`Done`, and `Keep`. If omitted, the board shows Backlog, Running, Blocked,
Review, and Done, with Keep hidden as before.

For example, to focus on active work and hide Done:

```toml
[board]
lanes = ["Backlog", "Running", "Blocked"]
```

The board's `v` overlay is the recommended way to configure lanes: move through
the list with the arrow keys, toggle visibility with Space, use Shift+arrow to
reorder, and press Enter to save.
The header reports tasks in hidden lanes, and `V` reveals all lanes for the
current board session. `D` advances a Blocked task to Review and a Review task
to Done. If Review is hidden, `D` moves Blocked tasks directly to Done.
Changing visibility itself never moves or deletes tasks.

Lane activity follows actual agent work across every lane: observed work moves
a task to Running, and observed completion or exit moves it to Blocked.
Attaching to or reopening a session preserves the current lane until work is
observed. An idle interactive agent process alone does not mean it is working.
Detection runs while the board is open, including while attached to a session.
Detection uses the supported agent's visible activity indicators and process
tree; unknown CLI output or very short turns between polls may be missed.

Agentboard currently supports `kiro-cli`, `codex`, and GitHub Copilot CLI
(`copilot`), and `pi`. Some terminal interaction
and completion detection remains specific to each supported CLI.

### Copilot autopilot

The built-in Copilot unattended profile grants tool permissions and suppresses
clarifying questions, but does not enable `--autopilot` by default. This keeps
control of when Copilot may continue through successive steps with you. To let
it work until it reports the task complete, add `"--autopilot"` to both of
the profile's argument lists (`args` and `resume_args`). You can also add
`"--max-autopilot-continues"` and a numeric limit to bound those continuations.

## One-time overrides

Global flags override the configuration for one command:

```bash
ab --agent codex board
ab --agent codex --model gpt-5.6-luna board
ab --agent copilot board
ab --profile interactive board
ab --yolo board
```

`--yolo` is shorthand for `--profile unattended`. The unattended profile may
disable the selected CLI's approval and sandbox protections. A worktree only
isolates Git changes; it is not a security boundary.

The selected executable must be installed, authenticated, and available on
`PATH`. Agentboard checks this before it starts a task and reports which
configuration entry to update when the executable cannot be found.

Agentboard records the selected agent when a task starts. Live tmux sessions
are inspected for their actual agent process, so tasks using different CLIs can
be monitored on the same board. If a legacy task has no recorded agent, a live
process is used to backfill it; otherwise the current default is the fallback.
