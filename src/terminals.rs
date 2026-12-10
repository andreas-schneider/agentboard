use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::tmux::{AGENT_WINDOW, SHELL_WINDOW};

#[derive(Deserialize, Serialize)]
struct Terminal {
    id: uuid::Uuid,
    generation: String,
    pane: String,
    group: String,
    window: String,
    agent_window: bool,
}

fn state_dir(task_id: &str) -> Result<PathBuf> {
    let id = uuid::Uuid::parse_str(task_id).context("invalid task ID for terminal storage")?;
    Ok(dirs::home_dir()
        .context("could not determine home directory")?
        .join(".agentboard/terminals")
        .join(id.to_string()))
}

fn tmux(args: &[&str]) -> Result<String> {
    tmux_at(None, args)
}

fn tmux_at(socket: Option<&str>, args: &[&str]) -> Result<String> {
    let mut command = Command::new("tmux");
    if let Some(socket) = socket {
        command.args(["-S", socket]);
    }
    let output = command.args(args).output().context("failed to run tmux")?;
    if !output.status.success() {
        bail!(
            "tmux {}: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?
        .trim_end_matches('\n')
        .to_owned())
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn helper(subcommand: &str, task_id: &str, generation: &str) -> Result<String> {
    let executable = std::env::current_exe()?;
    Ok(format!(
        "{} {subcommand} {task_id} {generation}",
        shell_quote(executable.to_str().context("non-UTF-8 Agentboard path")?)
    ))
}

/// Install the launcher only for this task. Shells already running in an
/// upgraded session keep their original process and configuration.
pub fn configure(session: &str, task_id: &str) -> Result<String> {
    let existing = tmux(&[
        "show-options",
        "-qv",
        "-t",
        session,
        "@ab-terminal-generation",
    ])?;
    if !existing.is_empty() {
        return Ok(existing);
    }

    let generation = uuid::Uuid::new_v4().to_string();
    let launch = helper("terminal-shell", task_id, &generation)?;
    let prune = helper("terminal-prune", task_id, &generation)?;
    let hook_command = format!("{prune} #{{q:socket_path}} {}", shell_quote(session));
    let hook = format!(
        "run-shell \"{}\"",
        hook_command
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$")
    );
    // Closing an entire task session (including server shutdown) makes the
    // session unavailable to the prune helper, leaving its records intact.
    tmux(&[
        "set-option",
        "-t",
        session,
        "default-command",
        &format!("exec {launch}"),
        ";",
        "set-hook",
        "-t",
        session,
        "after-kill-pane[90]",
        &hook,
        ";",
        "set-hook",
        "-t",
        session,
        "window-unlinked[90]",
        &hook,
        ";",
        "set-option",
        "-t",
        session,
        "@ab-terminal-generation",
        &generation,
    ])?;
    Ok(generation)
}

fn records(root: &Path) -> Result<Vec<Terminal>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut terminals = Vec::new();
    for entry in entries {
        let entry = entry?;
        let id = entry.file_name();
        if uuid::Uuid::parse_str(&id.to_string_lossy()).is_err() {
            continue;
        }
        match fs::read_to_string(entry.path().join("terminal.toml")) {
            Ok(record) => terminals.push(toml::from_str::<Terminal>(&record)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(terminals)
}

pub fn restore(session: &str, task_id: &str, working_dir: &str) -> Result<()> {
    let generation = configure(session, task_id)?;
    let root = state_dir(task_id)?;
    let mut terminals = records(&root)?;
    terminals.sort_by_key(|terminal| {
        terminal
            .pane
            .trim_start_matches('%')
            .parse::<u64>()
            .unwrap_or_default()
    });
    let mut have_shell = false;
    let mut windows = HashMap::new();
    let launch = helper("terminal-shell", task_id, &generation)?;

    for terminal in terminals {
        let cwd =
            fs::read_to_string(root.join(terminal.id.to_string()).join("cwd")).unwrap_or_default();
        let cwd = if Path::new(&cwd).is_dir() {
            &cwd
        } else {
            working_dir
        };
        let command = format!("exec {launch} {}", terminal.id);
        let target = if terminal.agent_window {
            Some(crate::tmux::agent_target(session))
        } else {
            windows.get(&terminal.group).cloned()
        };
        if let Some(target) = target {
            tmux(&["split-window", "-dh", "-t", &target, "-c", cwd, &command])?;
            tmux(&["select-layout", "-t", &target, "tiled"])?;
        } else {
            let window = tmux(&[
                "new-window",
                "-dP",
                "-F",
                "#{window_id}",
                "-t",
                session,
                "-n",
                &terminal.window,
                "-c",
                cwd,
                &command,
            ])?;
            windows.insert(terminal.group, window);
            have_shell |= terminal.window == SHELL_WINDOW;
        }
    }
    if !have_shell {
        new_shell_window(session, working_dir)?;
    }
    Ok(())
}

pub fn new_shell_window(session: &str, working_dir: &str) -> Result<()> {
    tmux(&[
        "new-window",
        "-d",
        "-t",
        session,
        "-n",
        SHELL_WINDOW,
        "-c",
        working_dir,
    ])?;
    Ok(())
}

fn save_record(path: &Path, terminal: &Terminal) -> Result<()> {
    let temporary = path.join("terminal.tmp");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(toml::to_string(terminal)?.as_bytes())?;
    file.sync_all()?;
    fs::rename(&temporary, path.join("terminal.toml"))?;
    File::open(path)?.sync_all()?;
    Ok(())
}

fn forget(path: &Path) -> Result<()> {
    match fs::remove_file(path.join("terminal.toml")) {
        Ok(()) => File::open(path)?.sync_all()?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub fn prune(task_id: &str, generation: &str, socket: &str, session: &str) -> Result<()> {
    let root = state_dir(task_id)?;
    // Read records first so a concurrently opening pane cannot be pruned
    // based on a snapshot taken before it existed.
    let records = records(&root)?;
    if tmux_at(
        Some(socket),
        &[
            "show-options",
            "-qv",
            "-t",
            session,
            "@ab-terminal-generation",
        ],
    )
    .as_deref()
    .ok()
        != Some(generation)
    {
        return Ok(());
    }
    let Ok(live) = tmux_at(
        Some(socket),
        &["list-panes", "-s", "-t", session, "-F", "#{pane_id}"],
    ) else {
        return Ok(());
    };
    let live: HashSet<_> = live.lines().collect();
    for record in records {
        if record.generation == generation && !live.contains(record.pane.as_str()) {
            forget(&root.join(record.id.to_string()))?;
        }
    }
    Ok(())
}

pub fn run_shell(task_id: &str, generation: &str, restored: Option<uuid::Uuid>) -> Result<i32> {
    let pane = std::env::var("TMUX_PANE").context("missing tmux pane ID")?;
    let window = tmux(&["display-message", "-p", "-t", &pane, "#{window_name}"])?;
    let window_id = tmux(&["display-message", "-p", "-t", &pane, "#{window_id}"])?;
    let shell = tmux(&["show-options", "-Av", "-t", &pane, "default-shell"])?;
    let id = restored.unwrap_or_else(uuid::Uuid::new_v4);
    let root = state_dir(task_id)?;
    let path = root.join(id.to_string());
    DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&path)?;

    let group = match restored {
        Some(_) => {
            let previous: Terminal =
                toml::from_str(&fs::read_to_string(path.join("terminal.toml"))?)?;
            tmux(&[
                "set-option",
                "-w",
                "-t",
                &window_id,
                "@ab-terminal-group",
                &previous.group,
            ])?;
            previous.group
        }
        None => {
            let existing = tmux(&[
                "show-options",
                "-wqv",
                "-t",
                &window_id,
                "@ab-terminal-group",
            ])?;
            if existing.is_empty() {
                format!("{generation}{window_id}")
            } else {
                existing
            }
        }
    };
    let terminal = Terminal {
        id,
        generation: generation.to_owned(),
        pane: pane.clone(),
        group,
        agent_window: window == AGENT_WINDOW,
        window,
    };
    save_record(&path, &terminal)?;
    File::open(&root)?.sync_all()?;
    if let Some(parent) = root.parent() {
        File::open(parent)?.sync_all()?;
    }

    fs::write(
        path.join("cwd"),
        std::env::current_dir()?.as_os_str().as_encoded_bytes(),
    )?;
    let mut command = shell_command(&shell, &path, id)?;
    let mut child = command
        .spawn()
        .with_context(|| format!("failed to launch {shell}"))?;
    let _ = tmux(&[
        "set-option",
        "-p",
        "-t",
        &pane,
        "@ab-shell-pid",
        &child.id().to_string(),
    ]);
    let status = child.wait()?;
    // The launcher can still query its pane after a normal shell exit.
    // During session/server teardown the pane is already gone.
    if status.code().is_some()
        && tmux(&[
            "show-options",
            "-qv",
            "-t",
            &pane,
            "@ab-terminal-generation",
        ])
        .as_deref()
        .ok()
            == Some(generation)
    {
        forget(&path)?;
    }
    Ok(status.code().unwrap_or(1))
}

fn shell_command(shell: &str, path: &Path, id: uuid::Uuid) -> Result<Command> {
    use std::os::unix::process::CommandExt;

    let name = Path::new(shell).file_name().and_then(|name| name.to_str());
    let mut command = Command::new(shell);
    command.env("AB_TERMINAL_DIR", path);
    if matches!(name, Some("bash" | "zsh")) {
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path.join("history"))?;
    }
    match name {
        Some("bash") => {
            let rc = path.join("bashrc");
            fs::write(&rc, include_str!("terminal.bash"))?;
            command.args(["--rcfile"]).arg(rc).arg("-i");
        }
        Some("zsh") => {
            // Keep zsh's login startup order while routing each user startup
            // file through the temporary ZDOTDIR.
            for name in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
                let mut rc = format!(
                    "ZDOTDIR=${{AB_USER_ZDOTDIR:-$HOME}}\n\
                     [[ -r $ZDOTDIR/{name} ]] && source \"$ZDOTDIR/{name}\"\n"
                );
                if name == ".zlogin" {
                    rc.push_str(include_str!("terminal.zsh"));
                } else {
                    rc.push_str("AB_USER_ZDOTDIR=$ZDOTDIR\nZDOTDIR=$AB_TERMINAL_DIR\n");
                }
                fs::write(path.join(name), rc)?;
            }
            command
                .env(
                    "AB_USER_ZDOTDIR",
                    std::env::var_os("ZDOTDIR").unwrap_or_default(),
                )
                .env("ZDOTDIR", path)
                .args(["-l", "-i"]);
        }
        Some("fish") => {
            command
                .env("AB_FISH_HISTORY", format!("agentboard_{}", id.simple()))
                .args(["-l", "-i", "-C", include_str!("terminal.fish")]);
        }
        Some(name) => {
            eprintln!("Agentboard: command history persistence is unavailable for {name}");
            command.arg0(format!("-{name}"));
        }
        None => bail!("invalid tmux default shell: {shell}"),
    }
    Ok(command)
}
