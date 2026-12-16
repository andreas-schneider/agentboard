use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, Instant};

struct Board(tempfile::TempDir);

impl Board {
    fn run(&self, program: &str, args: &[&str]) -> Output {
        let home = self.0.path();
        Command::new(program)
            .args(args)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("TMUX_TMPDIR", home)
            .env("SHELL", "/bin/bash")
            .output()
            .unwrap()
    }

    fn tmux(&self, args: &[&str]) -> String {
        checked(self.run("tmux", args))
    }

    fn ab(&self, args: &[&str]) -> Output {
        self.run(env!("CARGO_BIN_EXE_ab"), args)
    }

    fn send(&self, pane: &str, command: &str) {
        self.tmux(&["send-keys", "-t", pane, "-l", command]);
        self.tmux(&["send-keys", "-t", pane, "Enter"]);
    }

    fn capture(&self, pane: &str) -> String {
        self.tmux(&["capture-pane", "-p", "-t", pane])
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.run("tmux", &["kill-server"]);
    }
}

fn checked(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for tmux");
        thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn recovers_open_task_shells_and_their_histories_after_server_crash() {
    if std::env::var("AB_TMUX_ITEST").as_deref() != Ok("1") {
        return;
    }

    let board = Board(tempfile::tempdir().unwrap());
    let home = board.0.path();
    let work = home.join("work");
    let config = home.join("config/agentboard");
    std::fs::create_dir_all(work.join("sub")).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.toml"),
        "agent = 'pi'\n[agents.pi]\nprogram = '/bin/echo'\n",
    )
    .unwrap();
    std::fs::write(home.join(".bash_profile"), "PS1='ready$ '\n").unwrap();
    std::fs::write(home.join(".bash_history"), "echo SHARED_BEFORE_TASK\n").unwrap();
    std::fs::write(home.join(".hushlogin"), "").unwrap();

    let created = checked(board.ab(&["new", "terminal recovery", "-r", work.to_str().unwrap()]));
    let task = created
        .split_once('(')
        .unwrap()
        .1
        .trim_end()
        .trim_end_matches(')');
    let session = format!("ab-{task}");
    checked(board.ab(&["start", task]));

    let first = board.tmux(&[
        "display-message",
        "-p",
        "-t",
        &format!("{session}:shell"),
        "#{pane_id}",
    ]);
    let first = first.trim();
    let split = board.tmux(&["split-window", "-dP", "-F", "#{pane_id}", "-t", first]);
    let extra = board.tmux(&[
        "new-window",
        "-dP",
        "-F",
        "#{pane_id}",
        "-t",
        &session,
        "-n",
        "extra",
    ]);
    let closed = board.tmux(&[
        "new-window",
        "-dP",
        "-F",
        "#{pane_id}",
        "-t",
        &session,
        "-n",
        "closed",
    ]);
    for pane in [first, split.trim(), extra.trim(), closed.trim()] {
        wait_for(|| board.capture(pane).contains("ready$"));
    }
    board.send(first, "history; echo INITIAL_HISTORY_READY");
    wait_for(|| board.capture(first).contains("\nINITIAL_HISTORY_READY\n"));
    assert!(board.capture(first).contains("SHARED_BEFORE_TASK"));

    board.send(first, "cd sub; echo FIRST_HISTORY");
    board.send(split.trim(), "echo SPLIT_HISTORY; sleep 60");
    board.send(extra.trim(), "echo EXTRA_HISTORY");
    wait_for(|| board.capture(first).contains("\nFIRST_HISTORY\n"));
    wait_for(|| board.capture(split.trim()).contains("\nSPLIT_HISTORY\n"));
    wait_for(|| board.capture(extra.trim()).contains("\nEXTRA_HISTORY\n"));
    wait_for(|| {
        let shared = std::fs::read_to_string(home.join(".bash_history")).unwrap();
        ["FIRST_HISTORY", "SPLIT_HISTORY", "EXTRA_HISTORY"]
            .iter()
            .all(|marker| shared.contains(marker))
    });
    let late = board.tmux(&[
        "new-window",
        "-dP",
        "-F",
        "#{pane_id}",
        "-t",
        &session,
        "-n",
        "late",
    ]);
    wait_for(|| board.capture(late.trim()).contains("ready$"));
    board.send(late.trim(), "history | head -n 10; echo SHARED_READY");
    wait_for(|| board.capture(late.trim()).contains("\nSHARED_READY\n"));
    assert!(board
        .capture(late.trim())
        .contains("cd sub; echo FIRST_HISTORY"));
    board.tmux(&["kill-window", "-t", late.trim()]);
    board.tmux(&["kill-window", "-t", closed.trim()]);

    let records = || {
        let root = home.join(".agentboard/terminals");
        let task = std::fs::read_dir(root).unwrap().next().unwrap().unwrap();
        std::fs::read_dir(task.path())
            .unwrap()
            .filter(|item| {
                item.as_ref()
                    .unwrap()
                    .path()
                    .join("terminal.toml")
                    .is_file()
            })
            .count()
    };
    wait_for(|| records() == 3);
    let server = board.tmux(&["display-message", "-p", "#{pid}"]);
    checked(board.run("kill", &["-KILL", server.trim()]));
    wait_for(|| !board.run("tmux", &["list-sessions"]).status.success());

    // Attach rebuilds the task before tmux tries to attach to this non-TTY.
    let output = board.ab(&["attach", task]);
    assert!(String::from_utf8_lossy(&output.stdout).contains("Attaching to session"));
    let panes = board.tmux(&[
        "list-panes",
        "-s",
        "-t",
        &session,
        "-F",
        "#{window_name} #{pane_id}",
    ]);
    assert_eq!(panes.lines().count(), 4, "{panes}");
    assert_eq!(
        panes
            .lines()
            .filter(|line| line.starts_with("shell "))
            .count(),
        2
    );
    assert!(panes.lines().any(|line| line.starts_with("extra ")));

    let mut histories = Vec::new();
    for line in panes.lines().filter(|line| !line.starts_with("agent ")) {
        let (_, pane) = line.split_once(' ').unwrap();
        wait_for(|| board.capture(pane).contains("ready$"));
        board.send(pane, "history | head -n 5; echo HISTORY_READY");
        wait_for(|| board.capture(pane).contains("\nHISTORY_READY\n"));
        let cwd = board.tmux(&["display-message", "-p", "-t", pane, "#{pane_current_path}"]);
        histories.push((board.capture(pane), cwd));
    }
    for (history, _) in &histories {
        assert!(history.contains("echo SHARED_BEFORE_TASK"), "{histories:?}");
    }
    let terminal_root = std::fs::read_dir(home.join(".agentboard/terminals"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let private_histories: Vec<_> = std::fs::read_dir(terminal_root)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("history"))
        .filter(|path| path.is_file())
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    for marker in ["FIRST_HISTORY", "SPLIT_HISTORY", "EXTRA_HISTORY"] {
        assert_eq!(
            private_histories
                .iter()
                .filter(|history| history.contains(marker))
                .count(),
            1
        );
    }
    assert!(private_histories
        .iter()
        .all(|history| !history.contains("SHARED_BEFORE_TASK")));
    let (_, cwd) = histories
        .iter()
        .find(|(_, cwd)| cwd.trim() == work.join("sub").to_str().unwrap())
        .unwrap();
    assert_eq!(cwd.trim(), work.join("sub").to_str().unwrap());

    board.tmux(&["kill-server"]);
    wait_for(|| !board.run("tmux", &["list-sessions"]).status.success());
    board.ab(&["attach", task]);
    assert_eq!(
        board
            .tmux(&["list-panes", "-s", "-t", &session])
            .lines()
            .count(),
        4
    );
}
