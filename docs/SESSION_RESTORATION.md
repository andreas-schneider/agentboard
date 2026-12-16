# Session restoration

> Experimental feature: session restoration is not well tested yet. Use it
> with that limitation in mind and verify important work after an interruption.

Agentboard survives reboots and tmux server restarts. When you open `ab board`,
it automatically detects tasks that were Running but whose tmux sessions are
gone, and restores them:

1. **Recreates the tmux session** in the existing worktree (your code changes are safe on disk)
2. **Replays scrollback** from a continuously saved session log — scroll up to see what the agent was doing before the interruption
3. **Re-launches the configured agent** with its resume behavior so it can pick up where it left off

You'll see a notification like "🔄 Restored 3 interrupted tasks" and all tasks
are initially Blocked until the agent is observed working again.

Session output is continuously logged via tmux `pipe-pane` to
`<worktree>/.agentboard/session.log`. If no log is available (e.g., tasks
started before this feature), the agent still restarts — just without visible
scrollback history.

Tasks that can't be restored (e.g., the worktree was deleted) are moved to
Blocked so you can decide what to do.

## CLI terminals

Agentboard records each interactive shell started through the task's default
tmux launcher, including shells opened with new-window and split-pane.
Reopening the task from the board or with `ab attach <task>` recreates those
shells with their individual command history and last saved working directory.
If the directory has gone away, the shell starts in the task directory.
Restored panes are tiled within their windows. Running processes and CLI
scrollback are lost when the server goes down.

Closing a pane or window removes it from the restore list. Taking down the
entire task session keeps the list for the next reopen. Newly opened shells are
tracked after upgrading, and existing shells keep running with their original
history settings.

Bash and Zsh history files and terminal records live under
`~/.agentboard/terminals/<task-id>/`. Fish uses a named history in its normal
data directory. New Bash and Zsh shells load the user's shared history at
startup, then add their own commands to both the shared history file and their
pane's history file. Fish currently keeps its pane history separate from the
default Fish history. Bash saves before execution using a DEBUG trap. If the
shell already has a DEBUG trap, Agentboard leaves it in place and saves at the
next prompt. A command still running at the time of the crash may be missing
in that case. Other shells and panes started with an explicit tmux command
can use their own history settings. A sudden power loss can lose recent writes
still buffered by the operating system.
