use std::fmt;
use std::str::FromStr;

use anyhow::{anyhow, Context, Result};
use rusqlite::{params, Transaction, TransactionBehavior};

use crate::schedule::Schedule;

// ---------------------------------------------------------------------------
// TaskStatus
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    Backlog,
    Running,
    Blocked,
    Review,
    Done,
    /// A parked lane for unfinished work that is neither blocked nor done —
    /// e.g. a sketch of an idea worth revisiting later. Hidden on the board
    /// unless the user reveals it.
    Keep,
}

impl TaskStatus {
    /// Returns the ordered list of kanban column names.
    #[allow(dead_code)]
    pub fn all_columns() -> &'static [&'static str] {
        &["Backlog", "Running", "Blocked", "Review", "Done", "Keep"]
    }

    pub fn all() -> &'static [TaskStatus] {
        &[
            TaskStatus::Backlog,
            TaskStatus::Running,
            TaskStatus::Blocked,
            TaskStatus::Review,
            TaskStatus::Done,
            TaskStatus::Keep,
        ]
    }
}

impl fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            TaskStatus::Backlog => "Backlog",
            TaskStatus::Running => "Running",
            TaskStatus::Blocked => "Blocked",
            TaskStatus::Review => "Review",
            TaskStatus::Done => "Done",
            TaskStatus::Keep => "Keep",
        };
        write!(f, "{}", s)
    }
}

impl FromStr for TaskStatus {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "Backlog" => Ok(TaskStatus::Backlog),
            "Running" => Ok(TaskStatus::Running),
            "Blocked" => Ok(TaskStatus::Blocked),
            "Review" => Ok(TaskStatus::Review),
            // Migrate old statuses to Blocked
            "Finished" | "Failed" => Ok(TaskStatus::Blocked),
            "Done" => Ok(TaskStatus::Done),
            "Keep" => Ok(TaskStatus::Keep),
            other => Err(anyhow!("unknown task status: {}", other)),
        }
    }
}

// ---------------------------------------------------------------------------
// Task
// ---------------------------------------------------------------------------

pub struct BacklogOptions<'a> {
    pub is_meta: bool,
    pub agent_cli_change: Option<Option<&'a str>>,
}

#[derive(Clone, Debug)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub repo_path: String,
    /// Whether this task receives Agentboard board/task-management context.
    pub is_meta: bool,
    pub worktree_path: Option<String>,
    pub branch_name: Option<String>,
    pub tmux_session: Option<String>,
    /// Agent CLI that owns this task's session. Backlog and legacy tasks may
    /// not have one until they are started or detected from a live process.
    pub agent_cli: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub schedule: Option<Schedule>,
}

// ---------------------------------------------------------------------------
// TaskStore
// ---------------------------------------------------------------------------

pub struct TaskStore {
    conn: rusqlite::Connection,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskDependency {
    pub dependent_id: String,
    pub prerequisite_id: String,
}

const DEPENDENCIES_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS task_dependencies (
        dependent_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        prerequisite_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        PRIMARY KEY (dependent_id, prerequisite_id),
        CHECK (dependent_id != prerequisite_id)
    );
    CREATE INDEX IF NOT EXISTS task_dependencies_by_prerequisite
        ON task_dependencies(prerequisite_id);
";

/// Resources retained until deletion cleanup has been verified.
#[derive(Clone, Debug)]
pub struct PendingDeletion {
    pub id: String,
    pub repo_path: String,
    pub worktree_path: Option<String>,
    pub branch_name: Option<String>,
    pub tmux_session: Option<String>,
    pub last_error: Option<String>,
}

const PENDING_DELETIONS_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS pending_deletions (
    id TEXT PRIMARY KEY,
    repo_path TEXT NOT NULL,
    worktree_path TEXT,
    branch_name TEXT,
    tmux_session TEXT,
    last_error TEXT
);";

const SCHEDULE_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS task_schedules (
        task_id TEXT PRIMARY KEY,
        start_at INTEGER NOT NULL,
        launch_config TEXT NOT NULL,
        error TEXT
    );
    CREATE INDEX IF NOT EXISTS task_schedules_due ON task_schedules(start_at) WHERE error IS NULL;
    CREATE TRIGGER IF NOT EXISTS clear_schedule_on_status_change
    AFTER UPDATE OF status ON tasks WHEN NEW.status != 'Backlog'
    BEGIN DELETE FROM task_schedules WHERE task_id = NEW.id; END;
    CREATE TRIGGER IF NOT EXISTS clear_schedule_on_delete
    AFTER DELETE ON tasks
    BEGIN DELETE FROM task_schedules WHERE task_id = OLD.id; END;
";

fn read_schedule(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Schedule>> {
    let Some(at) = row.get(12)? else {
        return Ok(None);
    };
    let config: String = row.get(13)?;
    let config = toml::from_str(&config).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(13, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(Some(Schedule {
        at,
        config,
        error: row.get(14)?,
    }))
}

/// Add task-owned agent identity to databases created by older Agentboard
/// versions. SQLite has no portable `ADD COLUMN IF NOT EXISTS`, so inspect the
/// table first and keep startup migration idempotent.
fn ensure_agent_cli_column(conn: &rusqlite::Connection) -> Result<()> {
    let mut statement = conn
        .prepare("PRAGMA table_info(tasks)")
        .context("failed to inspect tasks schema")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if !columns.iter().any(|column| column == "agent_cli") {
        conn.execute("ALTER TABLE tasks ADD COLUMN agent_cli TEXT", [])
            .context("failed to add task agent column")?;
    }
    Ok(())
}

fn ensure_is_meta_column(conn: &rusqlite::Connection) -> Result<()> {
    let mut statement = conn
        .prepare("PRAGMA table_info(tasks)")
        .context("failed to inspect tasks schema")?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if !columns.iter().any(|column| column == "is_meta") {
        conn.execute(
            "ALTER TABLE tasks ADD COLUMN is_meta INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .context("failed to add task meta column")?;
    }
    Ok(())
}

impl TaskStore {
    /// Open (or create) the database at `~/.agentboard/agentboard.db`.
    pub fn open() -> Result<Self> {
        let home = dirs::home_dir().context("could not determine home directory")?;
        let db_dir = home.join(".agentboard");
        std::fs::create_dir_all(&db_dir)
            .with_context(|| format!("failed to create directory {}", db_dir.display()))?;

        let db_path = db_dir.join("agentboard.db");
        let conn = rusqlite::Connection::open(&db_path)
            .with_context(|| format!("failed to open database at {}", db_path.display()))?;

        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA busy_timeout=5000;
             PRAGMA foreign_keys=ON;",
        )
        .context("failed to set database pragmas")?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tasks (
                id            TEXT PRIMARY KEY,
                title         TEXT NOT NULL,
                description   TEXT NOT NULL,
                status        TEXT NOT NULL,
                repo_path     TEXT NOT NULL,
                worktree_path TEXT,
                branch_name   TEXT,
                tmux_session  TEXT,
                agent_cli     TEXT,
                is_meta       INTEGER NOT NULL DEFAULT 0,
                created_at    TEXT NOT NULL,
                updated_at    TEXT NOT NULL
            );",
        )
        .context("failed to create tasks table")?;

        ensure_agent_cli_column(&conn)?;
        ensure_is_meta_column(&conn)?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS deleted_tasks (
                id            TEXT PRIMARY KEY,
                title         TEXT NOT NULL,
                branch_name   TEXT,
                repo_path     TEXT NOT NULL,
                deleted_at    TEXT NOT NULL,
                had_unmerged_work INTEGER NOT NULL DEFAULT 0
            );",
        )
        .context("failed to create deleted_tasks table")?;

        conn.execute_batch(PENDING_DELETIONS_SCHEMA)
            .context("failed to create pending_deletions table")?;

        conn.execute_batch(SCHEDULE_SCHEMA)?;
        conn.execute_batch(DEPENDENCIES_SCHEMA)?;

        Ok(Self { conn })
    }

    /// Open an in-memory database for testing.
    #[cfg(test)]
    pub(crate) fn open_in_memory() -> Result<Self> {
        let conn =
            rusqlite::Connection::open_in_memory().context("failed to open in-memory database")?;

        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA busy_timeout=5000;
             PRAGMA foreign_keys=ON;",
        )
        .context("failed to set database pragmas")?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tasks (
                id            TEXT PRIMARY KEY,
                title         TEXT NOT NULL,
                description   TEXT NOT NULL,
                status        TEXT NOT NULL,
                repo_path     TEXT NOT NULL,
                worktree_path TEXT,
                branch_name   TEXT,
                tmux_session  TEXT,
                agent_cli     TEXT,
                is_meta       INTEGER NOT NULL DEFAULT 0,
                created_at    TEXT NOT NULL,
                updated_at    TEXT NOT NULL
            );",
        )
        .context("failed to create tasks table")?;

        ensure_agent_cli_column(&conn)?;
        ensure_is_meta_column(&conn)?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS deleted_tasks (
                id            TEXT PRIMARY KEY,
                title         TEXT NOT NULL,
                branch_name   TEXT,
                repo_path     TEXT NOT NULL,
                deleted_at    TEXT NOT NULL,
                had_unmerged_work INTEGER NOT NULL DEFAULT 0
            );",
        )
        .context("failed to create deleted_tasks table")?;

        conn.execute_batch(PENDING_DELETIONS_SCHEMA)
            .context("failed to create pending_deletions table")?;

        conn.execute_batch(SCHEDULE_SCHEMA)?;
        conn.execute_batch(DEPENDENCIES_SCHEMA)?;

        Ok(Self { conn })
    }

    /// Create a new task with `Backlog` status and a freshly generated UUID.
    #[cfg(test)]
    pub fn create_task(&self, title: &str, description: &str, repo_path: &str) -> Result<Task> {
        self.create_task_with_meta(title, description, repo_path, false)
    }

    /// Create a task, optionally with Agentboard board/task-management context.
    #[cfg(test)]
    pub fn create_task_with_meta(
        &self,
        title: &str,
        description: &str,
        repo_path: &str,
        is_meta: bool,
    ) -> Result<Task> {
        self.create_scheduled_task(title, description, repo_path, is_meta, None, None)
    }

    pub fn create_scheduled_task(
        &self,
        title: &str,
        description: &str,
        repo_path: &str,
        is_meta: bool,
        agent_cli: Option<&str>,
        schedule: Option<Schedule>,
    ) -> Result<Task> {
        let transaction = schedule
            .as_ref()
            .map(|_| self.launch_transaction())
            .transpose()?;
        let now = chrono::Utc::now().to_rfc3339();
        let task = Task {
            id: uuid::Uuid::new_v4().to_string(),
            title: title.to_string(),
            description: description.to_string(),
            status: TaskStatus::Backlog,
            repo_path: std::path::absolute(repo_path)?
                .to_string_lossy()
                .into_owned(),
            is_meta,
            worktree_path: None,
            branch_name: None,
            tmux_session: None,
            agent_cli: agent_cli.map(str::to_owned),
            created_at: now.clone(),
            updated_at: now,
            schedule,
        };

        self.conn
            .execute(
                "INSERT INTO tasks (id, title, description, status, repo_path,
                                    worktree_path, branch_name, tmux_session,
                                    agent_cli, is_meta, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    task.id,
                    task.title,
                    task.description,
                    task.status.to_string(),
                    task.repo_path,
                    task.worktree_path,
                    task.branch_name,
                    task.tmux_session,
                    task.agent_cli,
                    task.is_meta as i32,
                    task.created_at,
                    task.updated_at,
                ],
            )
            .context("failed to insert task")?;

        if let Some(transaction) = transaction {
            self.write_schedule(&task.id, task.schedule.as_ref())?;
            transaction.commit()?;
        }
        Ok(task)
    }

    pub fn launch_transaction(&self) -> Result<Transaction<'_>> {
        Ok(Transaction::new_unchecked(
            &self.conn,
            TransactionBehavior::Immediate,
        )?)
    }

    /// Add an edge from a task to work that must be completed first.
    pub fn add_dependency(&self, dependent: &str, prerequisite: &str) -> Result<()> {
        let tx = self.launch_transaction()?;
        let dependent = self.get_task(dependent)?.id;
        let prerequisite = self.get_task(prerequisite)?.id;
        anyhow::ensure!(dependent != prerequisite, "A task cannot depend on itself");

        let creates_cycle: bool = self.conn.query_row(
            "WITH RECURSIVE ancestors(id) AS (
                SELECT prerequisite_id FROM task_dependencies WHERE dependent_id = ?1
                UNION
                SELECT d.prerequisite_id FROM task_dependencies d
                JOIN ancestors a ON d.dependent_id = a.id
             ) SELECT EXISTS(SELECT 1 FROM ancestors WHERE id = ?2)",
            params![prerequisite, dependent],
            |row| row.get(0),
        )?;
        anyhow::ensure!(!creates_cycle, "Dependency would create a cycle");

        let inserted = self.conn.execute(
            "INSERT OR IGNORE INTO task_dependencies (dependent_id, prerequisite_id) VALUES (?1, ?2)",
            params![dependent, prerequisite],
        )?;
        anyhow::ensure!(inserted == 1, "Dependency already exists");
        tx.commit()?;
        Ok(())
    }

    pub fn remove_dependency(&self, dependent: &str, prerequisite: &str) -> Result<()> {
        let dependent = self.get_task(dependent)?.id;
        let prerequisite = self.get_task(prerequisite)?.id;
        let removed = self.conn.execute(
            "DELETE FROM task_dependencies WHERE dependent_id = ?1 AND prerequisite_id = ?2",
            params![dependent, prerequisite],
        )?;
        anyhow::ensure!(removed == 1, "Dependency does not exist");
        Ok(())
    }

    pub fn list_dependencies(&self) -> Result<Vec<TaskDependency>> {
        let mut stmt = self.conn.prepare(
            "SELECT dependent_id, prerequisite_id FROM task_dependencies
             ORDER BY dependent_id, prerequisite_id",
        )?;
        let dependencies = stmt
            .query_map([], |row| {
                Ok(TaskDependency {
                    dependent_id: row.get(0)?,
                    prerequisite_id: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(dependencies)
    }

    pub fn set_schedule(&self, id: &str, schedule: Option<&Schedule>) -> Result<()> {
        let transaction = self.launch_transaction()?;
        let task = self.get_task(id)?;
        anyhow::ensure!(
            task.status == TaskStatus::Backlog,
            "Only backlog tasks can be scheduled"
        );
        if schedule.is_some() && std::path::Path::new(&task.repo_path).is_relative() {
            self.update_task_details(id, &task.title, &task.description, &task.repo_path)?;
        }
        self.write_schedule(id, schedule)?;
        transaction.commit()?;
        Ok(())
    }

    fn write_schedule(&self, id: &str, schedule: Option<&Schedule>) -> Result<()> {
        if let Some(schedule) = schedule {
            let agent_cli: Option<String> =
                self.conn
                    .query_row("SELECT agent_cli FROM tasks WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })?;
            anyhow::ensure!(
                agent_cli
                    .as_ref()
                    .is_none_or(|cli| *cli == schedule.config.agent),
                "The task's agent CLI changed. Reopen the dialog and try again."
            );
            let changed = self.conn.execute(
                "INSERT INTO task_schedules (task_id, start_at, launch_config)
                 SELECT id, ?2, ?3 FROM tasks WHERE id = ?1 AND status = 'Backlog'
                 ON CONFLICT(task_id) DO UPDATE SET start_at = excluded.start_at,
                     launch_config = excluded.launch_config, error = NULL",
                params![id, schedule.at, toml::to_string(&schedule.config)?],
            )?;
            anyhow::ensure!(changed == 1, "Only backlog tasks can be scheduled");
        } else {
            self.conn
                .execute("DELETE FROM task_schedules WHERE task_id = ?1", [id])?;
        }
        Ok(())
    }

    pub fn due_schedules(&self, now: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT task_id FROM task_schedules WHERE start_at <= ?1 AND error IS NULL
             ORDER BY start_at, task_id",
        )?;
        let ids = stmt
            .query_map([now], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    pub fn schedule_is_due(&self, id: &str, now: i64) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_schedules
             WHERE task_id = ?1 AND start_at <= ?2 AND error IS NULL)",
            params![id, now],
            |row| row.get(0),
        )?)
    }

    pub fn has_pending_schedules(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_schedules WHERE error IS NULL)",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn fail_schedule(&self, id: &str, error: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE task_schedules SET error = ?2 WHERE task_id = ?1",
            params![id, error],
        )?;
        Ok(())
    }

    /// Return every task, ordered by `created_at`.
    pub fn list_tasks(&self) -> Result<Vec<Task>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, title, description, status, repo_path,
                        worktree_path, branch_name, tmux_session, agent_cli,
                        created_at, updated_at, is_meta, start_at, launch_config, error
                 FROM tasks LEFT JOIN task_schedules ON task_id = id
                 ORDER BY created_at",
            )
            .context("failed to prepare list query")?;

        let tasks = stmt
            .query_map([], |row| {
                Ok(Task {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    description: row.get(2)?,
                    status: TaskStatus::from_str(&row.get::<_, String>(3)?)
                        .unwrap_or(TaskStatus::Backlog),
                    repo_path: row.get(4)?,
                    worktree_path: row.get(5)?,
                    branch_name: row.get(6)?,
                    tmux_session: row.get(7)?,
                    agent_cli: row.get(8)?,
                    created_at: row.get(9)?,
                    updated_at: row.get(10)?,
                    is_meta: row.get::<_, i32>(11)? != 0,
                    schedule: read_schedule(row)?,
                })
            })
            .context("failed to execute list query")?
            .collect::<std::result::Result<Vec<_>, _>>()
            .context("failed to collect tasks")?;

        Ok(tasks)
    }

    /// Get a single task by exact id or by unique prefix match.
    ///
    /// If `id` is a prefix that matches exactly one task, that task is returned.
    /// If it matches zero or more than one, an error is returned.
    pub fn get_task(&self, id: &str) -> Result<Task> {
        // Treat the caller's value as a literal prefix, not a raw SQL LIKE
        // pattern. Otherwise `_` and `%` could match unrelated tasks.
        let escaped_id = id
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("{}%", escaped_id);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, title, description, status, repo_path,
                        worktree_path, branch_name, tmux_session, agent_cli,
                        created_at, updated_at, is_meta, start_at, launch_config, error
                 FROM tasks LEFT JOIN task_schedules ON task_id = id
                WHERE id LIKE ?1 ESCAPE '\\'",
            )
            .context("failed to prepare get query")?;

        let tasks: Vec<Task> = stmt
            .query_map(params![pattern], |row| {
                Ok(Task {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    description: row.get(2)?,
                    status: TaskStatus::from_str(&row.get::<_, String>(3)?)
                        .unwrap_or(TaskStatus::Backlog),
                    repo_path: row.get(4)?,
                    worktree_path: row.get(5)?,
                    branch_name: row.get(6)?,
                    tmux_session: row.get(7)?,
                    agent_cli: row.get(8)?,
                    created_at: row.get(9)?,
                    updated_at: row.get(10)?,
                    is_meta: row.get::<_, i32>(11)? != 0,
                    schedule: read_schedule(row)?,
                })
            })
            .context("failed to execute get query")?
            .collect::<std::result::Result<Vec<_>, _>>()
            .context("failed to collect tasks")?;

        match tasks.len() {
            0 => Err(anyhow!("no task found matching '{}'", id)),
            1 => Ok(tasks.into_iter().next().unwrap()),
            n => Err(anyhow!(
                "ambiguous task id prefix '{}' matches {} tasks",
                id,
                n
            )),
        }
    }

    /// Update only the status of a task.
    pub fn update_status(&self, id: &str, status: TaskStatus) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let rows = self
            .conn
            .execute(
                "UPDATE tasks SET status = ?1, updated_at = ?2 WHERE id = ?3",
                params![status.to_string(), now, id],
            )
            .context("failed to update task status")?;

        if rows == 0 {
            return Err(anyhow!("no task found with id '{}'", id));
        }
        Ok(())
    }

    /// Full update of the mutable fields: worktree_path, branch_name,
    /// tmux_session, agent_cli, and status.
    pub fn update_task(&self, task: &Task) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let rows = self
            .conn
            .execute(
                "UPDATE tasks
                 SET status        = ?1,
                     worktree_path = ?2,
                     branch_name   = ?3,
                     tmux_session  = ?4,
                     agent_cli     = ?5,
                     updated_at    = ?6
                 WHERE id = ?7",
                params![
                    task.status.to_string(),
                    task.worktree_path,
                    task.branch_name,
                    task.tmux_session,
                    task.agent_cli,
                    now,
                    task.id,
                ],
            )
            .context("failed to update task")?;

        if rows == 0 {
            return Err(anyhow!("no task found with id '{}'", task.id));
        }
        Ok(())
    }

    /// Record the agent discovered in a live task session without changing
    /// `updated_at`, which is also used by completion grace-period logic.
    pub fn update_agent_cli(&self, id: &str, agent_cli: &str) -> Result<()> {
        let rows = self
            .conn
            .execute(
                "UPDATE tasks SET agent_cli = ?1 WHERE id = ?2",
                params![agent_cli, id],
            )
            .context("failed to update task agent")?;
        if rows == 0 {
            return Err(anyhow!("no task found with id '{}'", id));
        }
        Ok(())
    }

    /// Update the user-editable fields of a task: title, description, repo_path.
    /// Only allowed while the task is in Backlog.
    pub fn update_task_details(
        &self,
        id: &str,
        title: &str,
        description: &str,
        repo_path: &str,
    ) -> Result<()> {
        let repo_path = std::path::absolute(repo_path)?;
        let now = chrono::Utc::now().to_rfc3339();
        let rows = self
            .conn
            .execute(
                "UPDATE tasks
                 SET title       = ?1,
                     description = ?2,
                     repo_path   = ?3,
                     updated_at  = ?4
                 WHERE id = ?5 AND status = 'Backlog'",
                params![title, description, repo_path.to_string_lossy(), now, id],
            )
            .context("failed to update task details")?;

        if rows == 0 {
            return Err(anyhow!(
                "Only backlog tasks can edit details or working directory"
            ));
        }
        Ok(())
    }

    /// Save the form as one update relative to task launch. An absent schedule
    /// change preserves the original launch profile and any launch error.
    pub fn update_backlog_task(
        &self,
        id: &str,
        title: &str,
        description: &str,
        repo_path: &str,
        options: BacklogOptions<'_>,
        schedule_change: Option<Option<&Schedule>>,
    ) -> Result<()> {
        let transaction = self.launch_transaction()?;
        self.update_task_details(id, title, description, repo_path)?;
        self.conn.execute(
            "UPDATE tasks SET is_meta = ?1 WHERE id = ?2",
            params![options.is_meta, id],
        )?;
        if let Some(agent_cli) = options.agent_cli_change {
            anyhow::ensure!(
                schedule_change.is_some() || self.get_task(id)?.schedule.is_none(),
                "The task's schedule changed. Reopen the task dialog and try again."
            );
            self.conn.execute(
                "UPDATE tasks SET agent_cli = ?1 WHERE id = ?2",
                params![agent_cli, id],
            )?;
        }
        if let Some(schedule) = schedule_change {
            self.write_schedule(id, schedule)?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn update_task_title(&self, id: &str, title: &str) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let changed = self.conn.execute(
            "UPDATE tasks SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![title, now, id],
        )?;
        anyhow::ensure!(changed == 1, "No task found with id '{id}'");
        Ok(())
    }

    /// Record a deletion and remove the task in one transaction. Resource
    /// cleanup can then run independently without leaving a visible task.
    pub fn remove_task_with_audit(&self, task: &Task, had_unmerged_work: bool) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let now = chrono::Utc::now().to_rfc3339();
        tx.execute(
            "INSERT OR REPLACE INTO deleted_tasks (id, title, branch_name, repo_path, deleted_at, had_unmerged_work)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                task.id,
                task.title,
                task.branch_name,
                task.repo_path,
                now,
                had_unmerged_work as i32,
            ],
        )
        .context("failed to log task deletion")?;
        tx.execute(
            "INSERT INTO pending_deletions (id, repo_path, worktree_path, branch_name, tmux_session)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                task.id,
                task.repo_path,
                task.worktree_path,
                task.branch_name,
                task.tmux_session,
            ],
        )
        .context("failed to queue task cleanup")?;
        // A scheduled launch might have attached a session since the UI checked the task.
        let rows = tx
            .execute(
                "DELETE FROM tasks WHERE id = ?1 AND updated_at = ?2",
                params![task.id, task.updated_at],
            )
            .context("failed to delete task")?;
        if rows == 0 {
            return Err(anyhow!(
                "Task changed during deletion. Refresh and try again."
            ));
        }
        tx.commit().context("failed to commit task deletion")?;
        Ok(())
    }

    pub fn pending_deletions(&self) -> Result<Vec<PendingDeletion>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, repo_path, worktree_path, branch_name, tmux_session, last_error
             FROM pending_deletions ORDER BY rowid",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(PendingDeletion {
                id: row.get(0)?,
                repo_path: row.get(1)?,
                worktree_path: row.get(2)?,
                branch_name: row.get(3)?,
                tmux_session: row.get(4)?,
                last_error: row.get(5)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .context("failed to load pending deletions")
    }

    pub fn finish_pending_deletion(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM pending_deletions WHERE id = ?1", params![id])
            .context("failed to finish task cleanup")?;
        Ok(())
    }

    pub fn fail_pending_deletion(&self, id: &str, error: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE pending_deletions SET last_error = ?2 WHERE id = ?1",
                params![id, error],
            )
            .context("failed to record task cleanup error")?;
        Ok(())
    }

    /// Atomically claim a Running task for restoration.
    ///
    /// Updates `updated_at` only if the task is still `Running` and its
    /// `updated_at` matches `expected_updated_at` (compare-and-swap). Returns
    /// `true` if the claim succeeded (this process won the race), `false` if
    /// another process already claimed or modified the task.
    pub fn claim_for_restore(&self, id: &str, expected_updated_at: &str) -> Result<bool> {
        let now = chrono::Utc::now().to_rfc3339();
        let rows = self
            .conn
            .execute(
                "UPDATE tasks
                 SET updated_at = ?1
                 WHERE id = ?2
                   AND status = 'Running'
                   AND updated_at = ?3",
                params![now, id, expected_updated_at],
            )
            .context("failed to claim task for restore")?;
        Ok(rows > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: create an in-memory store for testing.
    fn test_store() -> TaskStore {
        TaskStore::open_in_memory().expect("failed to open in-memory store")
    }

    #[test]
    fn dependencies_reject_cycles_and_clean_up_on_task_deletion() {
        let store = test_store();
        let a = store.create_task("A", "", "/tmp").unwrap();
        let b = store.create_task("B", "", "/tmp").unwrap();
        let c = store.create_task("C", "", "/tmp").unwrap();
        store.add_dependency(&b.id[..8], &a.id[..8]).unwrap();
        store.add_dependency(&c.id, &b.id).unwrap();
        assert!(store
            .add_dependency(&a.id, &c.id)
            .unwrap_err()
            .to_string()
            .contains("cycle"));
        assert!(store.add_dependency(&a.id, &a.id).is_err());
        assert!(store.add_dependency(&b.id, &a.id).is_err());
        assert_eq!(store.list_dependencies().unwrap().len(), 2);
        store.remove_dependency(&c.id, &b.id).unwrap();
        assert_eq!(store.list_dependencies().unwrap().len(), 1);
        store.remove_task_with_audit(&a, false).unwrap();
        assert!(store.list_dependencies().unwrap().is_empty());
    }

    #[test]
    fn create_and_get_roundtrip() {
        let store = test_store();
        let task = store
            .create_task("Fix login bug", "The login page crashes", "/tmp/myrepo")
            .unwrap();

        assert!(!task.id.is_empty());
        assert_eq!(task.title, "Fix login bug");
        assert_eq!(task.description, "The login page crashes");
        assert_eq!(task.status, TaskStatus::Backlog);
        assert_eq!(task.repo_path, "/tmp/myrepo");
        assert!(!task.is_meta);
        assert!(task.worktree_path.is_none());
        assert!(task.branch_name.is_none());
        assert!(task.tmux_session.is_none());
        assert!(task.agent_cli.is_none());
        assert!(!task.created_at.is_empty());
        assert_eq!(task.created_at, task.updated_at);

        let fetched = store.get_task(&task.id).unwrap();
        assert_eq!(fetched.id, task.id);
        assert_eq!(fetched.title, task.title);
        assert_eq!(fetched.description, task.description);
        assert_eq!(fetched.status, task.status);
        assert_eq!(fetched.repo_path, task.repo_path);
        assert_eq!(fetched.is_meta, task.is_meta);
        assert_eq!(fetched.worktree_path, task.worktree_path);
        assert_eq!(fetched.branch_name, task.branch_name);
        assert_eq!(fetched.tmux_session, task.tmux_session);
        assert_eq!(fetched.agent_cli, task.agent_cli);
        assert_eq!(fetched.created_at, task.created_at);
        assert_eq!(fetched.updated_at, task.updated_at);
    }

    #[test]
    fn get_task_by_prefix() {
        let store = test_store();
        let task = store.create_task("Prefix task", "", "/tmp/repo").unwrap();

        // UUIDs are 36 chars; use first 8 as prefix
        let prefix = &task.id[..8];
        let fetched = store.get_task(prefix).unwrap();
        assert_eq!(fetched.id, task.id);
    }

    #[test]
    fn meta_task_roundtrip_preserves_working_directory() {
        let store = test_store();
        let task = store
            .create_task_with_meta(
                "Review the board",
                "Inspect backlog",
                "/tmp/meta-workspace",
                true,
            )
            .unwrap();

        assert!(task.is_meta);
        assert_eq!(task.repo_path, "/tmp/meta-workspace");
        let fetched = store.get_task(&task.id).unwrap();
        assert!(fetched.is_meta);
        assert_eq!(fetched.repo_path, "/tmp/meta-workspace");
    }

    #[test]
    fn get_task_prefix_ambiguity() {
        let store = test_store();
        let t1 = store.create_task("Task A", "", "/tmp/repo").unwrap();
        let t2 = store.create_task("Task B", "", "/tmp/repo").unwrap();

        // Use a 1-char prefix: both UUIDs start with a hex character, so try
        // the first character of t1. If by extreme luck they differ, just use
        // full id (the real test is the error path).
        let prefix = &t1.id[..1];
        let result = store.get_task(prefix);

        if t2.id.starts_with(prefix) {
            // Expected: ambiguous
            assert!(result.is_err());
            let err_msg = result.unwrap_err().to_string();
            assert!(
                err_msg.contains("ambiguous"),
                "expected ambiguous error, got: {}",
                err_msg
            );
        } else {
            // Extremely unlikely but possible: the 1-char prefixes differ.
            // In that case, verify a valid match was returned.
            assert!(result.is_ok());
        }
    }

    #[test]
    fn get_task_not_found() {
        let store = test_store();
        let result = store.get_task("nonexistent-id-12345");
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("no task found"),
            "expected 'no task found' error, got: {}",
            err_msg
        );
    }

    #[test]
    fn list_tasks_empty() {
        let store = test_store();
        let tasks = store.list_tasks().unwrap();
        assert!(tasks.is_empty());
    }

    #[test]
    fn list_tasks_ordered_by_created_at() {
        let store = test_store();

        // Insert tasks with manually controlled created_at so ordering is deterministic.
        let ids: Vec<String> = (0..3)
            .map(|i| {
                let id = uuid::Uuid::new_v4().to_string();
                let ts = format!("2026-01-01T00:00:0{}+00:00", i);
                store
                    .conn
                    .execute(
                        "INSERT INTO tasks (id, title, description, status, repo_path,
                                            created_at, updated_at)
                         VALUES (?1, ?2, '', 'Backlog', '/tmp/repo', ?3, ?3)",
                        params![id, format!("Task {}", i), ts],
                    )
                    .unwrap();
                id
            })
            .collect();

        let tasks = store.list_tasks().unwrap();
        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[0].id, ids[0]);
        assert_eq!(tasks[1].id, ids[1]);
        assert_eq!(tasks[2].id, ids[2]);
    }

    #[test]
    fn update_status() {
        let store = test_store();
        let task = store.create_task("Status task", "", "/tmp/repo").unwrap();
        assert_eq!(task.status, TaskStatus::Backlog);

        store.update_status(&task.id, TaskStatus::Running).unwrap();

        let fetched = store.get_task(&task.id).unwrap();
        assert_eq!(fetched.status, TaskStatus::Running);
        // updated_at should have advanced
        assert!(fetched.updated_at >= task.updated_at);
    }

    #[test]
    fn update_status_nonexistent() {
        let store = test_store();
        let result = store.update_status("does-not-exist", TaskStatus::Running);
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("no task found"),
            "expected 'no task found' error, got: {}",
            err_msg
        );
    }

    #[test]
    fn update_task() {
        let store = test_store();
        let mut task = store.create_task("Update me", "", "/tmp/repo").unwrap();

        task.status = TaskStatus::Running;
        task.worktree_path = Some("/tmp/repo/.agentboard-worktrees/test".into());
        task.branch_name = Some("ab/test-branch".into());
        task.tmux_session = Some("ab-test1234".into());
        task.agent_cli = Some("codex".into());

        store.update_task(&task).unwrap();

        let fetched = store.get_task(&task.id).unwrap();
        assert_eq!(fetched.status, TaskStatus::Running);
        assert_eq!(
            fetched.worktree_path.as_deref(),
            Some("/tmp/repo/.agentboard-worktrees/test")
        );
        assert_eq!(fetched.branch_name.as_deref(), Some("ab/test-branch"));
        assert_eq!(fetched.tmux_session.as_deref(), Some("ab-test1234"));
        assert_eq!(fetched.agent_cli.as_deref(), Some("codex"));
    }

    #[test]
    fn migrates_legacy_tasks_table_with_agent_column() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                description TEXT NOT NULL,
                status TEXT NOT NULL,
                repo_path TEXT NOT NULL,
                worktree_path TEXT,
                branch_name TEXT,
                tmux_session TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );",
        )
        .unwrap();

        ensure_agent_cli_column(&conn).unwrap();
        ensure_agent_cli_column(&conn).unwrap();

        let columns = conn
            .prepare("PRAGMA table_info(tasks)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert!(columns.iter().any(|column| column == "agent_cli"));
    }

    #[test]
    fn discovered_agent_update_preserves_updated_at() {
        let store = test_store();
        let task = store.create_task("Detect agent", "", "/tmp/repo").unwrap();
        store.update_agent_cli(&task.id, "copilot").unwrap();
        let fetched = store.get_task(&task.id).unwrap();
        assert_eq!(fetched.agent_cli.as_deref(), Some("copilot"));
        assert_eq!(fetched.updated_at, task.updated_at);
    }

    #[test]
    fn update_task_details() {
        let store = test_store();
        let task = store
            .create_task("Original title", "Original desc", "/tmp/original")
            .unwrap();

        store
            .update_task_details(&task.id, "New title", "New desc", "/tmp/new")
            .unwrap();

        let fetched = store.get_task(&task.id).unwrap();
        assert_eq!(fetched.title, "New title");
        assert_eq!(fetched.description, "New desc");
        assert_eq!(fetched.repo_path, "/tmp/new");
        assert!(fetched.updated_at >= task.updated_at);
    }

    #[test]
    fn remove_task_with_audit_is_atomic() {
        let store = test_store();
        let task = store.create_task("Delete me", "", "/tmp/repo").unwrap();

        store.remove_task_with_audit(&task, true).unwrap();
        assert!(store.get_task(&task.id).is_err());
        let pending = store.pending_deletions().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, task.id);
        assert_eq!(pending[0].repo_path, task.repo_path);
        let had_unmerged: i32 = store
            .conn
            .query_row(
                "SELECT had_unmerged_work FROM deleted_tasks WHERE id = ?1",
                params![task.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(had_unmerged, 1);

        assert!(store.remove_task_with_audit(&task, false).is_err());
        let still_unmerged: i32 = store
            .conn
            .query_row(
                "SELECT had_unmerged_work FROM deleted_tasks WHERE id = ?1",
                params![task.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(still_unmerged, 1);
        assert_eq!(store.pending_deletions().unwrap().len(), 1);
    }

    #[test]
    fn claim_for_restore_success() {
        let store = test_store();
        let task = store.create_task("Restore me", "", "/tmp/repo").unwrap();

        // Move to Running first
        store.update_status(&task.id, TaskStatus::Running).unwrap();
        let running = store.get_task(&task.id).unwrap();

        let claimed = store
            .claim_for_restore(&task.id, &running.updated_at)
            .unwrap();
        assert!(claimed, "claim should succeed with correct updated_at");

        // After claiming, updated_at should have changed
        let after = store.get_task(&task.id).unwrap();
        assert_ne!(after.updated_at, running.updated_at);
    }

    #[test]
    fn claim_for_restore_wrong_timestamp() {
        let store = test_store();
        let task = store.create_task("Restore me", "", "/tmp/repo").unwrap();

        store.update_status(&task.id, TaskStatus::Running).unwrap();

        let claimed = store
            .claim_for_restore(&task.id, "1999-01-01T00:00:00+00:00")
            .unwrap();
        assert!(
            !claimed,
            "claim should fail with wrong updated_at timestamp"
        );
    }

    #[test]
    fn claim_for_restore_wrong_status() {
        let store = test_store();
        let task = store.create_task("Backlog task", "", "/tmp/repo").unwrap();

        // Task is Backlog, not Running — claim should fail
        let claimed = store.claim_for_restore(&task.id, &task.updated_at).unwrap();
        assert!(!claimed, "claim should fail for non-Running task");
    }
}
