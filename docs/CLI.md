# CLI reference

The board is the primary interface:

```bash
ab board [--repo /path/to/repository]
```

The remaining commands are useful for scripts or workflows that do not use the
TUI.

| Command | Description |
|---------|-------------|
| `ab new "title" [--dir /path] [-d "details"] [--meta]` | Create a backlog task; the working directory defaults to the current directory. Git directories get a worktree; other directories run directly. `--meta` supplies board/task-management context and, when no directory is supplied, an Agentboard-managed directory. `--repo` remains an alias for `--dir`. |
| `ab start <id>` | Start a task; Git working directories get a worktree, while other directories run directly in an agent session |
| `ab list` | List tasks |
| `ab show <id>` | Show task details and recent agent output |
| `ab attach <id>` | Attach to a task's tmux session |
| `ab edit <id> [-t title] [-d details] [--dir path]` | Edit a backlog task. `--repo` remains an alias for `--dir`. |
| `ab kill <id>` | Stop a running task's agent session |
| `ab done <id>` | Mark a task done while preserving its session and worktree |

Task IDs accept unique prefixes.

## Global options

These options may be used with `board`, `start`, and other commands:

| Option | Description |
|--------|-------------|
| `--agent <kiro-cli|codex|copilot|pi>` | Override the configured agent |
| `--model <model>` | Override the configured model |
| `--profile <interactive|unattended>` | Override the configured execution profile |
| `--yolo` | Use the unattended profile; conflicts with `--profile` |

See [Configuration](CONFIGURATION.md) for persistent defaults and safety
details. Run `ab --help` or `ab <command> --help` for the authoritative command
syntax.
