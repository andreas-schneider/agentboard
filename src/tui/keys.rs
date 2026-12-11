//! Keyboard input handling for each input mode.

use std::io::Stdout;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use crate::orchestrator;
use crate::prompts::QUICK_PROMPTS;
use crate::schedule;
use crate::store::{BacklogOptions, TaskStatus};
use crate::tmux;

use super::app::{AgentSelection, App, InputField, InputMode, Notification, PendingAction};
use super::{reenter_terminal, restore_terminal};

// ---------------------------------------------------------------------------
// Normal mode
// ---------------------------------------------------------------------------

pub fn handle_normal_key(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
    code: KeyCode,
) -> Result<()> {
    // If help overlay is showing, any key closes it
    if app.show_help {
        app.show_help = false;
        return Ok(());
    }

    match code {
        KeyCode::Char('q') | KeyCode::Esc => {
            app.should_quit = true;
        }

        // Navigation
        KeyCode::Char('h') | KeyCode::Left => {
            if app.selected_column > 0 {
                app.selected_column -= 1;
                app.selected_row = 0;
                app.capture_detail();
            }
        }
        KeyCode::Char('l') | KeyCode::Right => {
            if app.selected_column < app.columns.len() - 1 {
                app.selected_column += 1;
                app.selected_row = 0;
                app.capture_detail();
            }
        }
        KeyCode::Char('j') | KeyCode::Down => {
            let count = app.current_column_tasks().len();
            if count > 0 && app.selected_row < count - 1 {
                app.selected_row += 1;
                app.capture_detail();
            }
        }
        KeyCode::Up => {
            if app.selected_row > 0 {
                app.selected_row -= 1;
                app.capture_detail();
            }
        }

        // Send the selected task to the hidden "Keep" lane.
        KeyCode::Char('k') => {
            app.keep_task()?;
        }

        // Configure which lanes are visible and their order.
        KeyCode::Char('v') | KeyCode::Char('L') => {
            app.open_lane_config();
        }

        // Reveal every lane hidden by configuration for this session.
        KeyCode::Char('V') => {
            app.show_all_lanes();
            app.notify(Notification::info("All lanes shown for this session"));
        }

        // Tab cycles columns forward, Shift+Tab backward (BackTab)
        KeyCode::Tab => {
            app.selected_column = (app.selected_column + 1) % app.columns.len();
            app.selected_row = 0;
            app.capture_detail();
        }
        KeyCode::BackTab => {
            app.selected_column = if app.selected_column == 0 {
                app.columns.len() - 1
            } else {
                app.selected_column - 1
            };
            app.selected_row = 0;
            app.capture_detail();
        }

        // Scroll detail panel
        KeyCode::Char(']') => {
            if !app.detail_at_bottom {
                app.detail_scroll = app.detail_scroll.saturating_sub(3);
                if app.detail_scroll == 0 {
                    app.detail_at_bottom = true;
                }
            }
        }
        KeyCode::Char('[') => {
            app.detail_at_bottom = false;
            app.detail_scroll = app.detail_scroll.saturating_add(3);
        }

        // Enter: context-dependent action
        KeyCode::Enter => {
            if let Some(task) = app.selected_task() {
                match task.status {
                    TaskStatus::Running
                    | TaskStatus::Blocked
                    | TaskStatus::Review
                    | TaskStatus::Done
                    | TaskStatus::Keep => {
                        let task_id = task.id.clone();
                        let session_alive = task
                            .tmux_session
                            .as_ref()
                            .is_some_and(|s| tmux::session_exists(s));

                        if session_alive {
                            let session = task.tmux_session.as_ref().unwrap().clone();
                            tmux::ensure_task_windows(
                                &session,
                                &task.id,
                                task.worktree_path.as_deref().unwrap_or(&task.repo_path),
                            )?;
                            restore_terminal(terminal)?;
                            let _ = tmux::attach_session_with_poll(&session, || {
                                let _ = app.refresh_now();
                            });
                            app.refresh_now()?;
                            app.select_task_by_id(&task_id);
                            reenter_terminal(terminal, app)?;
                        } else {
                            // No live session — resume the configured harness and attach.
                            // Preserve the lane until activity detection observes work.
                            let task_clone = task.clone();
                            match orchestrator::resume_task(&app.store, &task_clone) {
                                Ok(updated) => {
                                    // Grace period prevents completion detection from
                                    // firing before the agent has launched.
                                    if updated.status == TaskStatus::Running {
                                        app.task_started_at
                                            .insert(updated.id.clone(), std::time::Instant::now());
                                    }
                                    app.refresh_now()?;
                                    if let Some(ref session) = updated.tmux_session {
                                        if tmux::session_exists(session) {
                                            let session = session.clone();
                                            tmux::ensure_task_windows(
                                                &session,
                                                &updated.id,
                                                updated
                                                    .worktree_path
                                                    .as_deref()
                                                    .unwrap_or(&updated.repo_path),
                                            )?;
                                            restore_terminal(terminal)?;
                                            let _ =
                                                tmux::attach_session_with_poll(&session, || {
                                                    let _ = app.refresh_now();
                                                });
                                            app.refresh_now()?;
                                            app.select_task_by_id(&task_id);
                                            reenter_terminal(terminal, app)?;
                                        } else {
                                            app.notify(Notification::warn(
                                                "Session created but not alive",
                                            ));
                                        }
                                    }
                                }
                                Err(e) => {
                                    app.notify(Notification::warn(format!("Resume failed: {}", e)));
                                }
                            }
                        }
                    }
                    TaskStatus::Backlog => {
                        app.start_task()?;
                    }
                }
            }
        }

        // Start task
        KeyCode::Char('s') => {
            app.start_task()?;
        }

        // Restart blocked task
        KeyCode::Char('R') => {
            app.restart_task()?;
        }

        // Refresh
        KeyCode::Char('r') => {
            app.refresh_now()?;
            app.notify(Notification::info("Refreshed"));
        }

        KeyCode::Char('t') => {
            if let Some(task) = app
                .selected_task()
                .filter(|task| task.status == TaskStatus::Backlog)
            {
                let value = schedule_input(
                    task.schedule
                        .as_ref()
                        .filter(|schedule| schedule.error.is_none()),
                );
                app.input_mode = InputMode::ScheduleTask {
                    task_id: task.id.clone(),
                    field: schedule_field(value),
                    agent_cli: task.agent_cli.clone(),
                };
            }
        }

        // New task (multi-field form)
        KeyCode::Char('n') => {
            let default_repo = match &app.repo_filter {
                Some(repo) => repo.clone(),
                None => std::env::current_dir()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default(),
            };
            let default_repo_len = default_repo.len();
            app.input_mode = InputMode::TaskForm {
                editing: None,
                agent: Box::new(AgentSelection::new(None)),
                fields: vec![
                    InputField {
                        label: "Title",
                        value: String::new(),
                        placeholder: "Short task description",
                        cursor_pos: 0,
                    },
                    InputField {
                        label: "Working directory",
                        value: default_repo,
                        placeholder: "/path/to/directory",
                        cursor_pos: default_repo_len,
                    },
                    InputField {
                        label: "Details",
                        value: String::new(),
                        placeholder: "Detailed prompt for the agent (optional)",
                        cursor_pos: 0,
                    },
                    schedule_field(String::new()),
                ],
                active_field: 0,
                is_meta: false,
                previous_working_directory: None,
            };
        }

        // Send message to running agent
        KeyCode::Char('m') => {
            if let Some(task) = app.selected_task() {
                if task.status == TaskStatus::Running || task.status == TaskStatus::Blocked {
                    app.input_mode = InputMode::SendMessage {
                        input: String::new(),
                        cursor_pos: 0,
                    };
                } else {
                    app.notify(Notification::warn("Can only message Running/Blocked tasks"));
                }
            }
        }

        // Quick prompts palette
        KeyCode::Char('p') => {
            if let Some(task) = app.selected_task() {
                if task.status == TaskStatus::Running || task.status == TaskStatus::Blocked {
                    app.input_mode = InputMode::QuickPrompts;
                } else {
                    app.notify(Notification::warn(
                        "Can only send prompts to Running/Blocked tasks",
                    ));
                }
            }
        }

        // Kill task
        KeyCode::Char('K') => {
            if let Some(task) = app.selected_task() {
                if task.status == TaskStatus::Running {
                    let id = task.id.clone();
                    app.input_mode = InputMode::Confirm {
                        prompt: format!("Kill task {}?", &id[..8]),
                        action: PendingAction::KillTask(id),
                    };
                } else {
                    app.notify(Notification::warn("Task is not running"));
                }
            }
        }

        // Mark done
        KeyCode::Char('D') => {
            app.advance_task()?;
        }

        // Edit task (title for any lane; full form for Backlog)
        KeyCode::Char('e') => {
            if let Some(task) = app.selected_task() {
                let task = task.clone();
                let title_len = task.title.len();
                // Backlog tasks have no worktree/agent yet, so every field is
                // safe to edit. Once a task has started, its working directory
                // and initial prompt (Details) are already consumed, so we only
                // allow renaming the task.
                if task.status == TaskStatus::Backlog {
                    let repo_len = task.repo_path.len();
                    let desc_len = task.description.len();
                    let fields = vec![
                        InputField {
                            label: "Title",
                            value: task.title.clone(),
                            placeholder: "Short task description",
                            cursor_pos: title_len,
                        },
                        InputField {
                            label: "Working directory",
                            value: task.repo_path.clone(),
                            placeholder: "/path/to/directory",
                            cursor_pos: repo_len,
                        },
                        InputField {
                            label: "Details",
                            value: task.description.clone(),
                            placeholder: "Detailed prompt for the agent (optional)",
                            cursor_pos: desc_len,
                        },
                        schedule_field(schedule_input(task.schedule.as_ref())),
                    ];
                    app.input_mode = InputMode::TaskForm {
                        editing: Some((task.id, task.schedule)),
                        agent: Box::new(AgentSelection::new(task.agent_cli)),
                        fields,
                        active_field: 0,
                        is_meta: task.is_meta,
                        previous_working_directory: None,
                    };
                } else {
                    app.input_mode = InputMode::EditTask {
                        task_id: task.id,
                        agent_cli: task.agent_cli,
                        fields: vec![InputField {
                            label: "Title",
                            value: task.title,
                            placeholder: "Short task description",
                            cursor_pos: title_len,
                        }],
                        active_field: 0,
                    };
                }
            }
        }

        // Delete task
        KeyCode::Char('x') => {
            if let Some(task) = app.selected_task() {
                let id = task.id.clone();
                app.check_and_delete_task(&id)?;
            }
        }

        // Help overlay
        KeyCode::Char('?') => {
            app.show_help = true;
        }

        // Working-directory filter: cycle through known directories.
        KeyCode::Char('f') => {
            app.cycle_repo_filter();
            let msg = match &app.repo_filter {
                Some(repo) => {
                    let name = repo.rsplit('/').next().unwrap_or(repo);
                    format!("Filter: {}", name)
                }
                None => "Filter: all repos".to_string(),
            };
            app.notify(Notification::info(msg));
        }

        // Working-directory filter: clear
        KeyCode::Char('F') => {
            app.clear_repo_filter();
            app.notify(Notification::info("Filter cleared — showing all repos"));
        }

        _ => {}
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Create or edit a backlog task
// ---------------------------------------------------------------------------

pub(super) fn schedule_input(schedule: Option<&schedule::Schedule>) -> String {
    schedule
        .and_then(|schedule| chrono::DateTime::from_timestamp(schedule.at, 0))
        .map(|at| at.with_timezone(&chrono::Local).to_rfc3339())
        .unwrap_or_default()
}

fn schedule_field(value: String) -> InputField {
    InputField {
        label: "Schedule start (optional)",
        cursor_pos: value.len(),
        value,
        placeholder: schedule::PLACEHOLDER,
    }
}

fn handle_schedule_field(field: &mut InputField, code: KeyCode) {
    match code {
        KeyCode::F(key @ 1..=3) => {
            field.value = schedule::QUICK_PICKS[usize::from(key - 1)].to_owned();
            field.cursor_pos = field.value.len();
        }
        KeyCode::F(4) => {
            field.value.clear();
            field.cursor_pos = 0;
        }
        _ => handle_field_key(field, code),
    }
}

pub fn handle_schedule_paste(app: &mut App, text: &str) {
    if let InputMode::ScheduleTask { field, .. } = &mut app.input_mode {
        handle_field_paste(field, text);
    }
}

pub fn handle_schedule_key(app: &mut App, code: KeyCode) -> Result<()> {
    let InputMode::ScheduleTask {
        task_id,
        field,
        agent_cli,
    } = &mut app.input_mode
    else {
        return Ok(());
    };
    match code {
        KeyCode::Esc => app.input_mode = InputMode::Normal,
        KeyCode::Enter | KeyCode::F(4) => {
            let result = if code == KeyCode::F(4) {
                Ok(None)
            } else if field.value.trim().is_empty() {
                Err(anyhow::anyhow!("Enter a start time or press F4 to clear"))
            } else {
                schedule::prepare(&field.value, agent_cli.as_deref())
            };
            match result.and_then(|schedule| {
                app.store.set_schedule(task_id, schedule.as_ref())?;
                Ok(schedule)
            }) {
                Ok(schedule) => {
                    app.input_mode = InputMode::Normal;
                    app.refresh_now()?;
                    let message = schedule.map_or_else(
                        || "Scheduled start cleared".into(),
                        |schedule| format!("Starts {}", schedule::display(schedule.at)),
                    );
                    app.notify(Notification::info(message));
                }
                Err(error) => app.notify(Notification::warn(format!("{error:#}"))),
            }
        }
        _ => handle_schedule_field(field, code),
    }
    Ok(())
}

pub fn handle_task_form_key(app: &mut App, key: KeyEvent) -> Result<()> {
    if let InputMode::TaskForm {
        agent,
        fields,
        active_field,
        ..
    } = &mut app.input_mode
    {
        if let Some(picker) = &mut agent.picker {
            match key.code {
                KeyCode::Esc => agent.picker = None,
                KeyCode::Up | KeyCode::BackTab => {
                    picker.cursor =
                        (picker.cursor + picker.options.len() - 1) % picker.options.len();
                }
                KeyCode::Down | KeyCode::Tab => {
                    picker.cursor = (picker.cursor + 1) % picker.options.len();
                }
                KeyCode::Enter => {
                    let option = &picker.options[picker.cursor];
                    if option.unavailable.is_none() {
                        agent.selected = option.cli.map(str::to_owned);
                        agent.picker = None;
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        if *active_field == fields.len() + 1
            && matches!(key.code, KeyCode::Enter | KeyCode::Char(' '))
        {
            agent.open();
            return Ok(());
        }
    }
    match key.code {
        KeyCode::Esc => {
            submit_task_form(app)?;
        }
        KeyCode::Tab | KeyCode::Down => {
            if let InputMode::TaskForm {
                ref fields,
                ref mut active_field,
                ..
            } = app.input_mode
            {
                // The meta toggle, agent selector, and dialog follow the text fields.
                *active_field = (*active_field + 1) % (fields.len() + 3);
            }
        }
        KeyCode::BackTab | KeyCode::Up => {
            if let InputMode::TaskForm {
                ref fields,
                ref mut active_field,
                ..
            } = app.input_mode
            {
                *active_field = if *active_field == 0 {
                    fields.len() + 2
                } else {
                    *active_field - 1
                };
            }
        }
        // Ctrl+S has its own terminal control sequence, unlike Ctrl+Enter,
        // which many terminals encode as an ordinary Enter.
        KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            submit_task_form(app)?;
        }
        KeyCode::Enter if task_form_toggle_is_active(app) => app.toggle_task_form_meta()?,
        KeyCode::Char(' ') if task_form_toggle_is_active(app) => app.toggle_task_form_meta()?,
        // Enter only submits when the dialog as a whole is active. If a single
        // non-Details field is active, move focus forward instead. Enter in
        // Details inserts a newline so multi-line input works as expected.
        KeyCode::Enter if task_form_dialog_is_active(app) => submit_task_form(app)?,
        // Some terminals or multiplexers do not pass bracketed-paste
        // sequences through. Treat a plain Enter in Details as text so a
        // multi-line paste can never create a task mid-paste. For other
        // single-line fields, treat Enter like Tab (advance focus).
        KeyCode::Enter => {
            if let InputMode::TaskForm {
                ref mut fields,
                ref mut active_field,
                ..
            } = app.input_mode
            {
                // Determine if the active slot is the Details multi-line field
                let is_details = *active_field == 2 && *active_field < fields.len();
                if is_details {
                    handle_field_paste(&mut fields[*active_field], "\n");
                } else {
                    // Advance focus to next slot (may wrap to dialog-level)
                    *active_field = (*active_field + 1) % (fields.len() + 3);
                }
            }
        }
        _ => {
            if let InputMode::TaskForm {
                ref mut fields,
                active_field,
                ..
            } = app.input_mode
            {
                if active_field < fields.len() {
                    if active_field == 3 {
                        handle_schedule_field(&mut fields[active_field], key.code);
                    } else {
                        handle_field_key(&mut fields[active_field], key.code);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Insert a terminal paste into the active task form field.
///
/// Bracketed paste delivers embedded newlines as text rather than `Enter` key
/// events, so pasting a multi-line prompt cannot submit the form.
pub fn handle_task_form_paste(app: &mut App, text: &str) {
    if let InputMode::TaskForm {
        ref mut fields,
        active_field,
        ..
    } = app.input_mode
    {
        if active_field < fields.len() {
            handle_field_paste(&mut fields[active_field], text);
        }
    }
}

fn task_form_toggle_is_active(app: &App) -> bool {
    matches!(
        &app.input_mode,
        InputMode::TaskForm {
            fields,
            active_field,
            ..
        } if *active_field == fields.len()
    )
}

/// Dialog-level focus follows the agent selector.
fn task_form_dialog_is_active(app: &App) -> bool {
    matches!(
        &app.input_mode,
        InputMode::TaskForm {
            fields,
            active_field,
            ..
        } if *active_field == fields.len() + 2
    )
}

fn submit_task_form(app: &mut App) -> Result<()> {
    if let InputMode::TaskForm {
        ref editing,
        ref fields,
        ref agent,
        is_meta,
        ..
    } = app.input_mode
    {
        let title = fields[0].value.trim().to_string();
        let repo = fields[1].value.trim().to_string();
        let description = fields[2].value.trim().to_string();
        if title.is_empty() {
            if editing.is_none() && description.is_empty() {
                app.input_mode = InputMode::Normal;
            } else {
                app.notify(Notification::warn("Title cannot be empty"));
            }
            return Ok(());
        }
        let input = fields[3].value.trim();
        let agent_cli = agent.selected.clone();
        let original_schedule = editing.as_ref().and_then(|(_, schedule)| schedule.as_ref());
        let schedule_result = if editing.is_some() && input == schedule_input(original_schedule) {
            match original_schedule {
                Some(original) if agent.selected != agent.original => {
                    schedule::prepare_at(original.at, agent_cli.as_deref())
                        .map(|schedule| Some(Some(schedule)))
                }
                _ => Ok(None),
            }
        } else {
            schedule::prepare(input, agent_cli.as_deref()).map(Some)
        };
        let schedule_change = match schedule_result {
            Ok(change) => change,
            Err(error) => {
                app.notify(Notification::warn(format!("{error:#}")));
                return Ok(());
            }
        };
        if let Some((id, _)) = editing {
            let id = id.clone();
            app.edit_backlog_task(
                &id,
                &title,
                &description,
                &repo,
                BacklogOptions {
                    is_meta,
                    agent_cli_change: (agent.original != agent.selected)
                        .then_some(agent_cli.as_deref()),
                },
                schedule_change,
            )?;
        } else {
            app.create_new_task(
                &title,
                &description,
                &repo,
                is_meta,
                agent_cli.as_deref(),
                schedule_change.flatten(),
            )?;
        }
        app.input_mode = InputMode::Normal;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Title-only edit for tasks outside the backlog
// ---------------------------------------------------------------------------

pub fn handle_edit_task_key(app: &mut App, key: KeyEvent) -> Result<()> {
    match key.code {
        KeyCode::Esc => submit_edit_task(app)?,
        KeyCode::Tab | KeyCode::Down => {
            if let InputMode::EditTask {
                ref fields,
                ref mut active_field,
                ..
            } = app.input_mode
            {
                *active_field = (*active_field + 1) % (fields.len() + 1);
            }
        }
        KeyCode::BackTab | KeyCode::Up => {
            if let InputMode::EditTask {
                ref fields,
                ref mut active_field,
                ..
            } = app.input_mode
            {
                *active_field = if *active_field == 0 {
                    fields.len()
                } else {
                    *active_field - 1
                };
            }
        }
        // See New Task: Ctrl+S is a terminal-portable submit key.
        KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            submit_edit_task(app)?;
        }
        KeyCode::Enter if edit_task_dialog_is_active(app) => submit_edit_task(app)?,
        KeyCode::Enter => {
            if let InputMode::EditTask {
                fields,
                active_field,
                ..
            } = &mut app.input_mode
            {
                *active_field = fields.len();
            }
        }
        _ => {
            if let InputMode::EditTask {
                ref mut fields,
                active_field,
                ..
            } = app.input_mode
            {
                if active_field < fields.len() {
                    handle_field_key(&mut fields[active_field], key.code);
                }
            }
        }
    }
    Ok(())
}

/// Insert a terminal paste into the active Edit Task form field.
pub fn handle_edit_task_paste(app: &mut App, text: &str) {
    if let InputMode::EditTask {
        ref mut fields,
        active_field,
        ..
    } = app.input_mode
    {
        if active_field < fields.len() {
            handle_field_paste(&mut fields[active_field], text);
        }
    }
}

fn edit_task_dialog_is_active(app: &App) -> bool {
    matches!(
        &app.input_mode,
        InputMode::EditTask { fields, active_field, .. } if *active_field == fields.len()
    )
}

fn submit_edit_task(app: &mut App) -> Result<()> {
    if let InputMode::EditTask {
        ref task_id,
        ref fields,
        ..
    } = app.input_mode
    {
        let task_id = task_id.clone();
        let title = fields[0].value.trim().to_string();
        if title.is_empty() {
            app.notify(Notification::warn("Title cannot be empty"));
        } else {
            app.input_mode = InputMode::Normal;
            app.edit_task(&task_id, &title)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Send message
// ---------------------------------------------------------------------------

pub fn handle_send_message_key(app: &mut App, code: KeyCode) -> Result<()> {
    match code {
        KeyCode::Esc => {
            app.input_mode = InputMode::Normal;
        }
        KeyCode::Enter => {
            if let InputMode::SendMessage { ref input, .. } = app.input_mode {
                let msg = input.trim().to_string();
                if !msg.is_empty() {
                    app.input_mode = InputMode::Normal;
                    app.send_message_to_agent(&msg)?;
                    return Ok(());
                }
            }
            app.input_mode = InputMode::Normal;
        }
        KeyCode::Left => {
            if let InputMode::SendMessage {
                ref input,
                ref mut cursor_pos,
            } = app.input_mode
            {
                if *cursor_pos > 0 {
                    *cursor_pos = prev_char_boundary(input, *cursor_pos);
                }
            }
        }
        KeyCode::Right => {
            if let InputMode::SendMessage {
                ref input,
                ref mut cursor_pos,
            } = app.input_mode
            {
                if *cursor_pos < input.len() {
                    *cursor_pos = next_char_boundary(input, *cursor_pos);
                }
            }
        }
        KeyCode::Home => {
            if let InputMode::SendMessage {
                ref mut cursor_pos, ..
            } = app.input_mode
            {
                *cursor_pos = 0;
            }
        }
        KeyCode::End => {
            if let InputMode::SendMessage {
                ref input,
                ref mut cursor_pos,
            } = app.input_mode
            {
                *cursor_pos = input.len();
            }
        }
        KeyCode::Backspace => {
            if let InputMode::SendMessage {
                ref mut input,
                ref mut cursor_pos,
            } = app.input_mode
            {
                if *cursor_pos > 0 {
                    let prev = prev_char_boundary(input, *cursor_pos);
                    input.drain(prev..*cursor_pos);
                    *cursor_pos = prev;
                }
            }
        }
        KeyCode::Delete => {
            if let InputMode::SendMessage {
                ref mut input,
                ref mut cursor_pos,
            } = app.input_mode
            {
                if *cursor_pos < input.len() {
                    let next = next_char_boundary(input, *cursor_pos);
                    input.drain(*cursor_pos..next);
                }
            }
        }
        KeyCode::Char(c) => {
            if let InputMode::SendMessage {
                ref mut input,
                ref mut cursor_pos,
            } = app.input_mode
            {
                input.insert(*cursor_pos, c);
                *cursor_pos += c.len_utf8();
            }
        }
        _ => {}
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Confirm dialog
// ---------------------------------------------------------------------------

pub fn handle_confirm_key(app: &mut App, code: KeyCode) -> Option<PendingAction> {
    match code {
        KeyCode::Char('y') | KeyCode::Char('Y') => {
            if let InputMode::Confirm { ref action, .. } = app.input_mode {
                let action = action.clone();
                app.input_mode = InputMode::Normal;
                return Some(action);
            }
        }
        _ => {
            // Any other key cancels
            app.input_mode = InputMode::Normal;
            app.notify(Notification::info("Cancelled"));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Quick prompts palette
// ---------------------------------------------------------------------------

pub fn handle_quick_prompt_key(app: &mut App, code: KeyCode) -> Result<()> {
    match code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('p') => {
            app.input_mode = InputMode::Normal;
        }
        KeyCode::Char(c) if c.is_ascii_digit() || c.is_ascii_lowercase() => {
            if let Some(qp) = QUICK_PROMPTS.iter().find(|qp| qp.key == c) {
                app.input_mode = InputMode::Normal;
                app.send_message_to_agent(qp.prompt)?;
                app.notify(Notification::info(format!("⚡ Sent: {}", qp.label,)));
            }
        }
        _ => {
            app.input_mode = InputMode::Normal;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Lane configuration overlay
// ---------------------------------------------------------------------------

pub fn handle_lane_config_key(app: &mut App, key: KeyEvent) -> Result<()> {
    if matches!(key.code, KeyCode::Esc) {
        app.input_mode = InputMode::Normal;
        return Ok(());
    }
    if matches!(key.code, KeyCode::Enter) {
        let settings = match &app.input_mode {
            InputMode::ConfigureLanes { lanes, .. } => lanes.clone(),
            _ => return Ok(()),
        };
        return app.save_lane_config(&settings);
    }

    if let InputMode::ConfigureLanes { lanes, selected } = &mut app.input_mode {
        let reorder = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Up => {
                if *selected > 0 {
                    if reorder {
                        lanes.swap(*selected, *selected - 1);
                    }
                    *selected -= 1;
                }
            }
            KeyCode::Down => {
                if *selected + 1 < lanes.len() {
                    if reorder {
                        lanes.swap(*selected, *selected + 1);
                    }
                    *selected += 1;
                }
            }
            KeyCode::Char(' ') => {
                if lanes[*selected].visible && lanes.iter().filter(|lane| lane.visible).count() == 1
                {
                    app.notify(Notification::warn("At least one lane must remain visible"));
                } else {
                    lanes[*selected].visible = !lanes[*selected].visible;
                }
            }
            KeyCode::Char('a') => {
                for lane in lanes.iter_mut() {
                    lane.visible = true;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared field editing helpers
// ---------------------------------------------------------------------------

/// Handle a key event for a single InputField (cursor movement, insert, delete).
fn handle_field_key(field: &mut InputField, code: KeyCode) {
    match code {
        KeyCode::Left => {
            if field.cursor_pos > 0 {
                field.cursor_pos = prev_char_boundary(&field.value, field.cursor_pos);
            }
        }
        KeyCode::Right => {
            if field.cursor_pos < field.value.len() {
                field.cursor_pos = next_char_boundary(&field.value, field.cursor_pos);
            }
        }
        KeyCode::Home => {
            field.cursor_pos = 0;
        }
        KeyCode::End => {
            field.cursor_pos = field.value.len();
        }
        KeyCode::Backspace => {
            if field.cursor_pos > 0 {
                let prev = prev_char_boundary(&field.value, field.cursor_pos);
                field.value.drain(prev..field.cursor_pos);
                field.cursor_pos = prev;
            }
        }
        KeyCode::Delete => {
            if field.cursor_pos < field.value.len() {
                let next = next_char_boundary(&field.value, field.cursor_pos);
                field.value.drain(field.cursor_pos..next);
            }
        }
        KeyCode::Char(c) => {
            field.value.insert(field.cursor_pos, c);
            field.cursor_pos += c.len_utf8();
        }
        _ => {}
    }
}

/// Insert pasted text at the cursor, normalizing terminal line endings for
/// consistent rendering and storage on every platform.
fn handle_field_paste(field: &mut InputField, text: &str) {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    field.value.insert_str(field.cursor_pos, &text);
    field.cursor_pos += text.len();
}

/// Find the byte offset of the previous character boundary.
fn prev_char_boundary(s: &str, pos: usize) -> usize {
    let mut p = pos.saturating_sub(1);
    while p > 0 && !s.is_char_boundary(p) {
        p -= 1;
    }
    p
}

/// Find the byte offset of the next character boundary.
fn next_char_boundary(s: &str, pos: usize) -> usize {
    let mut p = pos + 1;
    while p < s.len() && !s.is_char_boundary(p) {
        p += 1;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::{
        handle_confirm_key, handle_edit_task_key, handle_field_paste, handle_lane_config_key,
        handle_task_form_key, AgentSelection,
    };
    use crate::store::{BacklogOptions, TaskStatus, TaskStore};
    use crate::tui::app::{App, InputField, InputMode, PendingAction};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn confirmation_dismisses_dialog_before_deletion_runs() {
        let store = TaskStore::open_in_memory().unwrap();
        let task = store.create_task("Delete", "", "/tmp/repo").unwrap();
        let mut app = App::new(store, None).unwrap();
        app.input_mode = InputMode::Confirm {
            prompt: "Delete anyway?".into(),
            action: PendingAction::DeleteTask(task.id.clone()),
        };

        let action = handle_confirm_key(&mut app, KeyCode::Char('y'));

        assert!(matches!(action, Some(PendingAction::DeleteTask(id)) if id == task.id));
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.store.get_task(&task.id).is_ok());
    }

    #[test]
    fn paste_inserts_multiline_text_at_cursor_without_losing_unicode() {
        let mut field = InputField {
            label: "Details",
            value: "before after".to_string(),
            placeholder: "",
            cursor_pos: "before ".len(),
        };

        handle_field_paste(&mut field, "first line\r\nsecond 🚀\rthird");

        assert_eq!(field.value, "before first line\nsecond 🚀\nthirdafter");
        assert_eq!(
            field.cursor_pos,
            "before first line\nsecond 🚀\nthird".len()
        );
    }

    #[test]
    fn submitting_empty_new_task_closes_form_without_creating_task() {
        let store = TaskStore::open_in_memory().unwrap();
        let mut app = App::new(store, None).unwrap();
        app.input_mode = InputMode::TaskForm {
            editing: None,
            agent: Box::new(AgentSelection::new(None)),
            fields: vec![
                InputField {
                    label: "Title",
                    value: String::new(),
                    placeholder: "",
                    cursor_pos: 0,
                },
                InputField {
                    label: "Working directory",
                    value: String::new(),
                    placeholder: "",
                    cursor_pos: 0,
                },
                InputField {
                    label: "Details",
                    value: String::new(),
                    placeholder: "",
                    cursor_pos: 0,
                },
            ],
            active_field: 0,
            is_meta: false,
            previous_working_directory: None,
        };

        handle_task_form_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        )
        .unwrap();

        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.tasks.is_empty());
    }

    #[test]
    fn edit_task_enter_navigates_and_esc_saves() {
        let store = TaskStore::open_in_memory().unwrap();
        let schedule = crate::schedule::Schedule {
            at: 1,
            config: crate::config::EffectiveConfig {
                agent: "codex".into(),
                profile: "saved-profile".into(),
                program: "codex".into(),
                args: vec![],
                resume_args: vec![],
            },
            error: None,
        };
        let task = store
            .create_scheduled_task(
                "Old",
                "Old details",
                "/tmp/repo",
                true,
                None,
                Some(schedule),
            )
            .unwrap();
        store.fail_schedule(&task.id, "failed launch").unwrap();
        let original = store.get_task(&task.id).unwrap().schedule;
        let schedule_field = super::schedule_field(super::schedule_input(original.as_ref()));
        let mut app = App::new(store, None).unwrap();
        app.input_mode = InputMode::TaskForm {
            editing: Some((task.id.clone(), original)),
            agent: Box::new(AgentSelection::new(None)),
            is_meta: true,
            previous_working_directory: None,
            fields: vec![
                InputField {
                    label: "Title",
                    value: "New".into(),
                    placeholder: "",
                    cursor_pos: 3,
                },
                InputField {
                    label: "Working directory",
                    value: "/tmp/repo".into(),
                    placeholder: "",
                    cursor_pos: 9,
                },
                InputField {
                    label: "Details",
                    value: "Line one".into(),
                    placeholder: "",
                    cursor_pos: 8,
                },
                schedule_field,
            ],
            active_field: 0,
        };

        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        handle_task_form_key(&mut app, enter).unwrap();
        assert!(matches!(
            app.input_mode,
            InputMode::TaskForm {
                active_field: 1,
                ..
            }
        ));
        assert_eq!(app.store.get_task(&task.id).unwrap().title, "Old");

        handle_task_form_key(&mut app, enter).unwrap();
        handle_task_form_key(&mut app, enter).unwrap();
        let InputMode::TaskForm {
            fields,
            active_field,
            ..
        } = &app.input_mode
        else {
            panic!("expected edit form");
        };
        assert_eq!(*active_field, 2);
        assert_eq!(fields[2].value, "Line one\n");

        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        handle_task_form_key(&mut app, tab).unwrap();
        handle_task_form_key(&mut app, tab).unwrap();
        handle_task_form_key(
            &mut app,
            KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        )
        .unwrap();
        handle_task_form_key(&mut app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)).unwrap();
        assert!(matches!(app.input_mode, InputMode::Normal));
        let saved = app.store.get_task(&task.id).unwrap();
        assert_eq!(saved.title, "New");
        assert_eq!(saved.description, "Line one");
        assert_eq!(saved.repo_path, "/tmp/repo");
        assert!(!saved.is_meta);
        let schedule = saved.schedule.unwrap();
        assert_eq!(schedule.at, 1);
        assert_eq!(schedule.config.profile, "saved-profile");
        assert_eq!(schedule.error.as_deref(), Some("failed launch"));

        app.store
            .update_backlog_task(
                &task.id,
                &saved.title,
                &saved.description,
                &saved.repo_path,
                BacklogOptions {
                    is_meta: false,
                    agent_cli_change: None,
                },
                Some(None),
            )
            .unwrap();
        assert!(app.store.get_task(&task.id).unwrap().schedule.is_none());
    }

    #[test]
    fn agent_picker_saves_explicit_cli_and_can_restore_default() {
        use crate::tui::app::{AgentOption, AgentPicker};

        let store = TaskStore::open_in_memory().unwrap();
        let mut app = App::new(store, None).unwrap();
        let fields = vec![
            InputField {
                label: "Title",
                value: "Choose agent".into(),
                placeholder: "",
                cursor_pos: 0,
            },
            InputField {
                label: "Working directory",
                value: "/tmp".into(),
                placeholder: "",
                cursor_pos: 0,
            },
            InputField {
                label: "Details",
                value: String::new(),
                placeholder: "",
                cursor_pos: 0,
            },
            super::schedule_field(String::new()),
        ];
        let mut agent = AgentSelection::new(None);
        // Fixed availability keeps the keyboard test independent of installed CLIs.
        agent.picker = Some(AgentPicker {
            options: vec![
                AgentOption {
                    cli: None,
                    label: "Board default".into(),
                    unavailable: None,
                },
                AgentOption {
                    cli: Some("pi"),
                    label: "pi".into(),
                    unavailable: Some("Executable not found".into()),
                },
                AgentOption {
                    cli: Some("codex"),
                    label: "codex".into(),
                    unavailable: None,
                },
            ],
            cursor: 0,
        });
        app.input_mode = InputMode::TaskForm {
            editing: None,
            active_field: fields.len() + 1,
            fields: fields.clone(),
            agent: Box::new(agent),
            is_meta: false,
            previous_working_directory: None,
        };
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let save = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        handle_task_form_key(&mut app, down).unwrap();
        handle_task_form_key(&mut app, enter).unwrap();
        assert!(matches!(&app.input_mode, InputMode::TaskForm { agent, .. }
            if agent.selected.is_none() && agent.picker.is_some()));
        handle_task_form_key(&mut app, down).unwrap();
        handle_task_form_key(&mut app, enter).unwrap();
        handle_task_form_key(&mut app, save).unwrap();
        let task = app.tasks[0].clone();
        assert_eq!(task.agent_cli.as_deref(), Some("codex"));

        let mut agent = AgentSelection::new(task.agent_cli);
        agent.selected = None;
        app.input_mode = InputMode::TaskForm {
            editing: Some((task.id.clone(), None)),
            fields,
            active_field: 0,
            agent: Box::new(agent),
            is_meta: false,
            previous_working_directory: None,
        };
        handle_task_form_key(&mut app, save).unwrap();
        assert!(app.store.get_task(&task.id).unwrap().agent_cli.is_none());
    }

    #[test]
    fn title_only_edit_uses_dialog_enter_or_ctrl_s_to_save() {
        let store = TaskStore::open_in_memory().unwrap();
        let task = store.create_task("Old", "Details", "/tmp/repo").unwrap();
        let mut app = App::new(store, None).unwrap();
        let edit_form = || InputMode::EditTask {
            task_id: task.id.clone(),
            agent_cli: None,
            fields: vec![InputField {
                label: "Title",
                value: "New".into(),
                placeholder: "",
                cursor_pos: 3,
            }],
            active_field: 0,
        };
        app.input_mode = edit_form();

        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        handle_edit_task_key(&mut app, enter).unwrap();
        assert!(matches!(
            app.input_mode,
            InputMode::EditTask {
                active_field: 1,
                ..
            }
        ));
        assert_eq!(app.store.get_task(&task.id).unwrap().title, "Old");
        handle_edit_task_key(&mut app, enter).unwrap();
        assert_eq!(app.store.get_task(&task.id).unwrap().title, "New");

        app.input_mode = edit_form();
        handle_edit_task_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        )
        .unwrap();
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert_eq!(app.store.get_task(&task.id).unwrap().description, "Details");
    }

    #[test]
    fn lane_arrows_navigate_without_reordering() {
        let mut app = App::new(TaskStore::open_in_memory().unwrap(), None).unwrap();
        app.open_lane_config();

        handle_lane_config_key(&mut app, KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)).unwrap();

        let InputMode::ConfigureLanes { lanes, selected } = &app.input_mode else {
            panic!("expected lane configuration mode");
        };
        assert_eq!(*selected, 1);
        assert_eq!(lanes[0].status, TaskStatus::Backlog);
        assert_eq!(lanes[1].status, TaskStatus::Running);
    }

    #[test]
    fn shifted_lane_arrows_reorder_and_follow_lane() {
        let mut app = App::new(TaskStore::open_in_memory().unwrap(), None).unwrap();
        app.open_lane_config();

        handle_lane_config_key(&mut app, KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT))
            .unwrap();

        let InputMode::ConfigureLanes { lanes, selected } = &app.input_mode else {
            panic!("expected lane configuration mode");
        };
        assert_eq!(*selected, 1);
        assert_eq!(lanes[0].status, TaskStatus::Running);
        assert_eq!(lanes[1].status, TaskStatus::Backlog);
    }
}
