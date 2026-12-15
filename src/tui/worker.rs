//! Worker thread: owns the `Session`, runs prompts, and bridges approval prompts to the UI.
//!
//! The approval code reads answers from a `BufRead` and writes questions to a `Write`. Here both
//! are channels: the writer forwards question text to the UI, and the reader blocks until the UI
//! sends an answer line. No approval logic changes; only where the text goes.
use crate::agent::{LoopResult, ProgressEvent, ProgressSink};
use crate::{Cli, Profile, Session};
use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

/// Work for the worker. No `Debug`: `Connect` carries a secret.
pub enum Cmd {
    Prompt(String),
    PromptWithImages {
        text: String,
        images: Vec<crate::agent::ImageAttachment>,
    },
    Shell(String),
    SetProfile(Profile),
    Connect {
        name: Option<String>,
        key: String,
    },
    Connections,
    SwitchProvider,
    Rollback(Option<usize>),
    /// Re-read `.devcode.json` (after `/init` wrote it).
    Reload,
    ListModels,
    ListEfforts,
    SetModel(String),
    SetProvider(String),
    /// `None` clears the effort setting.
    SetEffort(Option<String>),
    /// Forget the conversation (`/clear`).
    ClearHistory,
    /// Manually compact the conversation (`/compact`).
    Compact,
    /// Save the status line items (`/statusline`).
    SaveStatusline(Vec<String>),
    /// Persist optional Vim composer mode (`/vim`).
    SetVim(bool),
    /// Saved conversations for `/resume`.
    ListConversations,
    /// Continue a saved conversation; empty means the latest.
    Resume(String),
    /// Inspect or modify structured tasks (`/tasks ...`).
    Tasks(Option<String>),
    /// Show detailed token, cache, and cost usage (`/usage`).
    Usage,
    /// Show the workspace diff in a scrollable modal (`/diff`).
    Diff,
    /// Export the saved conversation to a create-new path (`/export PATH`).
    Export(String),
    /// Fork the active or a selected saved conversation (`/fork [ID]`).
    Fork(String),
    /// Show conversation branching tree (`/tree`).
    Tree,
    /// List prompt rewind points in the active conversation (`/rewind` / double-Esc).
    RewindList,
    /// Rewind (or branch) the active conversation to before 1-based `turn`.
    Rewind {
        turn: usize,
        mode: crate::RewindMode,
    },
    /// Search user prompts saved in recent conversations (`Ctrl-R`).
    PromptHistory,
    /// Scan bounded workspace paths for composer mentions (`@`).
    FileMentions,
}

pub enum Ev {
    Progress(ProgressEvent),
    /// Question text from the approval code; shown when `NeedInput` follows.
    PromptText(String),
    /// The worker is blocked until the UI answers.
    NeedInput,
    Done(Box<LoopResult>),
    Shell(Result<String, String>),
    Failed(String),
    Info(Vec<String>),
    /// Provider label and context window after a connect, reload or switch.
    Provider(String, Option<u64>, Option<&'static str>),
    /// Updated context window after background catalog refresh.
    ContextWindow(Option<u64>, Option<&'static str>),
    Models(Result<Vec<String>, String>),
    /// Credentialed providers for the quick switcher.
    Connections(Vec<String>),
    /// Effort values the current model accepts (empty: none).
    Efforts(Vec<String>),
    /// Managed background processes still running.
    Processes(usize),
    /// Saved conversations as (picker label, id), newest first.
    Conversations(Vec<(String, String)>),
    /// Corrupt or unreadable saved conversation files, with diagnostics.
    ConversationDiagnostics(Vec<(std::path::PathBuf, String)>),
    /// A saved conversation was loaded; its messages rebuild the transcript.
    Resumed(
        Vec<crate::agent::Message>,
        Vec<crate::conversation::SavedToolResult>,
    ),
    /// Manual compaction finished.
    Compacted {
        summary: String,
        estimated_tokens: u64,
    },
    /// Result of `/diff`.
    Diff(Result<String, String>),
    /// Bounded, newest-first prompt history for fuzzy search.
    PromptHistory(Vec<String>),
    /// Current conversation forked to a new id.
    Forked(String),
    /// Conversation tree rows `(display_label, conversation_id)` for `/tree`.
    Tree(Vec<(String, String)>),
    /// Rewind points in the active conversation for `/rewind` / double-Esc.
    RewindPoints(Vec<crate::RewindPoint>),
    /// Active conversation rewound (or forked) to an earlier prompt.
    Rewound(Box<crate::RewindOutcome>),
    /// Workspace-relative file candidates for the `@` picker.
    FileMentions(Vec<String>),
}

pub struct ChannelWriter(pub Sender<Ev>);
impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = self
            .0
            .send(Ev::PromptText(String::from_utf8_lossy(buf).into_owned()));
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct ChannelReader {
    pub answers: Receiver<String>,
    pub events: Sender<Ev>,
    buf: Vec<u8>,
    pos: usize,
}
impl ChannelReader {
    pub fn new(answers: Receiver<String>, events: Sender<Ev>) -> Self {
        Self {
            answers,
            events,
            buf: Vec::new(),
            pos: 0,
        }
    }
}
impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let n = available.len().min(out.len());
        out[..n].copy_from_slice(&available[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl BufRead for ChannelReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.pos >= self.buf.len() {
            let _ = self.events.send(Ev::NeedInput);
            match self.answers.recv() {
                Ok(mut line) => {
                    if !line.ends_with('\n') {
                        line.push('\n');
                    }
                    self.buf = line.into_bytes();
                    self.pos = 0;
                }
                // UI is gone: behave like closed stdin so the edit is rejected.
                Err(_) => return Ok(&[]),
            }
        }
        Ok(&self.buf[self.pos..])
    }
    fn consume(&mut self, amt: usize) {
        self.pos = (self.pos + amt).min(self.buf.len());
    }
}

pub fn spawn(
    mut session: Session,
    cli: Cli,
    commands: Receiver<Cmd>,
    events: Sender<Ev>,
) -> std::thread::JoinHandle<()> {
    let progress = events.clone();
    session.progress = Some(ProgressSink(Arc::new(move |e| {
        let _ = progress.send(Ev::Progress(e));
    })));
    std::thread::spawn(move || {
        while let Ok(cmd) = commands.recv() {
            handle(&mut session, &cli, cmd, &events);
            let _ = events.send(Ev::Processes(session.running_processes()));
        }
    })
}

fn handle_tasks_cmd(
    session: &mut Session,
    arg: Option<&str>,
) -> Result<Vec<String>, crate::DevCodeError> {
    let trimmed = arg.unwrap_or("").trim();
    if trimmed.is_empty() {
        let list = session.tasks();
        if list.is_empty() {
            return Ok(vec![
                "no active tasks (use /tasks add TITLE, /tasks done|fail|block|pending ID, /tasks rm ID)"
                    .into(),
            ]);
        }
        return Ok(list.format_summary().lines().map(str::to_owned).collect());
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let verb = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();
    match verb {
        "add" if !rest.is_empty() => {
            let next = session.tasks().items.len() + 1;
            let id = format!("t{next}");
            session.add_task(crate::discipline::TaskItem::new(id.clone(), rest))?;
            Ok(vec![format!("added task {id}: {rest}")])
        }
        "rm" | "remove" if !rest.is_empty() => {
            session.remove_task(rest)?;
            Ok(vec![format!("removed task {rest}")])
        }
        status_word => {
            let Some(status) = crate::discipline::TaskStatus::parse(status_word) else {
                return Err(crate::DevCodeError::Config(
                    "usage: /tasks [add TITLE | done|in_progress|pending|fail|block ID | rm ID]"
                        .into(),
                ));
            };
            if rest.is_empty() {
                return Err(crate::DevCodeError::Config(format!(
                    "usage: /tasks {status_word} ID"
                )));
            }
            session.set_task_status(rest, status, None)?;
            Ok(vec![format!("task {rest} -> {}", status.as_str())])
        }
    }
}

fn switched(
    session: &Session,
    result: Result<Option<String>, crate::DevCodeError>,
    events: &Sender<Ev>,
) {
    let _ = events.send(match result {
        Ok(_) => Ev::Provider(
            session.provider_label(),
            session.context_window(),
            session.context_window_source(),
        ),
        Err(e) => Ev::Failed(e.to_string()),
    });
}

/// After connect / provider switch / reload, fetch the catalog so `/model` is ready
/// (same pattern as peer TUIs that populate a model picker on auth).
fn prefetch_models(session: &Session, events: &Sender<Ev>) {
    let result = session.list_models().map_err(|e| e.to_string());
    let ok = result.is_ok();
    let _ = events.send(Ev::Models(result));
    if ok {
        let _ = events.send(Ev::ContextWindow(
            session.context_window(),
            session.context_window_source(),
        ));
    }
}

fn prefetch_if_ready(session: &Session, events: &Sender<Ev>) {
    if let Some(note) = session.startup_note() {
        let _ = events.send(Ev::Info(vec![note]));
    } else {
        prefetch_models(session, events);
    }
}

fn show_conversation(session: &Session, messages: Vec<crate::agent::Message>, events: &Sender<Ev>) {
    let _ = events.send(Ev::Resumed(
        messages,
        session.resume_tool_results().to_vec(),
    ));
    let tasks = session.tasks();
    let incomplete = tasks.unfinished_required();
    if !incomplete.is_empty() {
        let mut lines = vec![format!("{} incomplete required task(s):", incomplete.len())];
        for t in incomplete {
            lines.push(format!("  {} {}: {}", t.status.marker(), t.id, t.title));
        }
        let _ = events.send(Ev::Info(lines));
    }
}

fn handle(session: &mut Session, cli: &Cli, cmd: Cmd, events: &Sender<Ev>) {
    match cmd {
        Cmd::Shell(command) => {
            let _ = events.send(Ev::Shell(session.shell(&command)));
        }
        Cmd::Prompt(text) => {
            let ev = match session.prompt(&text) {
                Ok(result) => Ev::Done(Box::new(result)),
                Err(e) => Ev::Failed(e.to_string()),
            };
            let _ = events.send(ev);
        }
        Cmd::PromptWithImages { text, images } => {
            let ev = match session.prompt_with_images(&text, images) {
                Ok(result) => Ev::Done(Box::new(result)),
                Err(e) => Ev::Failed(e.to_string()),
            };
            let _ = events.send(ev);
        }
        Cmd::SetProfile(profile) => session.profile = profile,
        Cmd::Connect { name, key } => {
            let result = session.connect_with(name.as_deref(), true, move || Ok(key));
            match result {
                Ok(()) => {
                    let _ = events.send(Ev::Provider(
                        session.provider_label(),
                        session.context_window(),
                        session.context_window_source(),
                    ));
                    prefetch_models(session, events);
                }
                Err(e) => {
                    let _ = events.send(Ev::Failed(e.to_string()));
                }
            }
        }
        Cmd::ClearHistory => session.clear_history(),
        Cmd::Compact => match session.compact() {
            Ok(report) if !report.compacted => {
                let _ = events.send(Ev::Info(vec!["nothing to compact yet".into()]));
            }
            Ok(report) => {
                let summary = format!(
                    "Compacted conversation: {} -> {} messages (~{} -> ~{} tokens). Full history: {}",
                    report.before_messages,
                    report.after_messages,
                    report.before_tokens,
                    report.after_tokens,
                    report
                        .archive_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "none".into())
                );
                let _ = events.send(Ev::Compacted {
                    summary,
                    estimated_tokens: report.after_tokens,
                });
            }
            Err(e) => {
                let _ = events.send(Ev::Failed(e.to_string()));
            }
        },
        Cmd::ListConversations => {
            let list = session
                .conversations()
                .into_iter()
                .map(|c| {
                    let label = format!(
                        "{}  · {} · {} {}",
                        if c.title.is_empty() {
                            "(untitled)"
                        } else {
                            &c.title
                        },
                        crate::conversation::age(c.updated),
                        c.turns,
                        if c.turns == 1 { "prompt" } else { "prompts" }
                    );
                    (label, c.id)
                })
                .collect();
            let _ = events.send(Ev::Conversations(list));
            let diagnostics = session
                .conversation_diagnostics()
                .into_iter()
                .filter_map(|(path, error)| {
                    let name = path.file_name()?.to_string_lossy().into_owned();
                    Some((path, format!("{name}: {error}")))
                })
                .collect();
            let _ = events.send(Ev::ConversationDiagnostics(diagnostics));
        }
        Cmd::Resume(id) => match session.resume(&id) {
            Ok(messages) => {
                show_conversation(session, messages, events);
            }
            Err(e) => {
                let _ = events.send(Ev::Failed(e.to_string()));
            }
        },
        Cmd::Tasks(arg) => {
            let lines = handle_tasks_cmd(session, arg.as_deref());
            match lines {
                Ok(lines) => {
                    let _ = events.send(Ev::Info(lines));
                }
                Err(e) => {
                    let _ = events.send(Ev::Failed(e.to_string()));
                }
            }
        }
        Cmd::Usage => {
            let _ = events.send(Ev::Info(session.usage_lines()));
        }
        Cmd::Diff => {
            let _ = events.send(Ev::Diff(session.diff().map_err(|e| e.to_string())));
        }
        Cmd::Export(path) => match session.export(std::path::Path::new(&path)) {
            Ok(()) => {
                let _ = events.send(Ev::Info(vec![format!("conversation exported to {path}")]));
            }
            Err(error) => {
                let _ = events.send(Ev::Failed(error.to_string()));
            }
        },
        Cmd::Fork(source) => match session.fork(&source) {
            Ok(id) => {
                if !source.is_empty() {
                    show_conversation(session, session.history.clone(), events);
                }
                let _ = events.send(Ev::Forked(id));
            }
            Err(error) => {
                let _ = events.send(Ev::Failed(error.to_string()));
            }
        },
        Cmd::Tree => {
            let _ = events.send(Ev::Tree(session.conversation_tree()));
        }
        Cmd::RewindList => {
            let _ = events.send(Ev::RewindPoints(session.rewind_points()));
        }
        Cmd::Rewind { turn, mode } => match session.rewind_to(turn, mode) {
            Ok(outcome) => {
                let _ = events.send(Ev::Rewound(Box::new(outcome)));
            }
            Err(error) => {
                let _ = events.send(Ev::Failed(error.to_string()));
            }
        },
        Cmd::PromptHistory => {
            let history = std::env::current_dir()
                .map(|root| saved_prompt_history(&crate::state::dir(&root).join("conversations")))
                .unwrap_or_default();
            let _ = events.send(Ev::PromptHistory(history));
        }
        Cmd::FileMentions => {
            let files = std::env::current_dir()
                .map(|root| super::fuzzy::file_candidates(&root))
                .unwrap_or_default();
            let _ = events.send(Ev::FileMentions(files));
        }
        Cmd::SaveStatusline(items) => {
            if let Err(e) = session.save_statusline(items) {
                let _ = events.send(Ev::Failed(e.to_string()));
            }
        }
        Cmd::SetVim(enabled) => {
            if let Err(e) = session.save_vim_mode(enabled) {
                let _ = events.send(Ev::Failed(e.to_string()));
            }
        }
        Cmd::Connections => {
            let _ = events.send(match session.connections() {
                Ok(lines) if lines.is_empty() => Ev::Info(vec!["no stored connections".into()]),
                Ok(lines) => Ev::Info(connection_rows(&lines)),
                Err(e) => Ev::Failed(e.to_string()),
            });
        }
        Cmd::SwitchProvider => {
            let _ = events.send(match session.connections() {
                Ok(lines) => Ev::Connections(connection_rows(&lines)),
                Err(e) => Ev::Failed(e.to_string()),
            });
        }
        Cmd::Reload => match session.reload(cli) {
            Ok(()) => {
                let _ = events.send(Ev::Provider(
                    session.provider_label(),
                    session.context_window(),
                    session.context_window_source(),
                ));
                prefetch_if_ready(session, events);
            }
            Err(e) => {
                let _ = events.send(Ev::Failed(e.to_string()));
            }
        },
        Cmd::ListModels => {
            prefetch_models(session, events);
        }
        Cmd::ListEfforts => {
            let _ = events.send(Ev::Efforts(session.effort_levels()));
        }
        Cmd::SetModel(id) => {
            let result = session.set_model(&id);
            switched(session, result, events);
        }
        Cmd::SetProvider(name) => match session.set_provider(&name) {
            Ok(_) => {
                let _ = events.send(Ev::Provider(
                    session.provider_label(),
                    session.context_window(),
                    session.context_window_source(),
                ));
                prefetch_if_ready(session, events);
            }
            Err(e) => {
                let _ = events.send(Ev::Failed(e.to_string()));
            }
        },
        Cmd::SetEffort(level) => {
            let result = session.set_effort(level.as_deref());
            switched(session, result, events);
        }
        Cmd::Rollback(step) => {
            let root = match std::env::current_dir() {
                Ok(r) => r,
                Err(e) => {
                    let _ = events.send(Ev::Failed(e.to_string()));
                    return;
                }
            };
            let _ = events.send(match crate::manifest::rollback_latest(&root, step) {
                Ok(report) => {
                    let mut lines: Vec<String> = report
                        .restored_paths
                        .iter()
                        .map(|p| format!("restored {}", p.display()))
                        .collect();
                    lines.extend(
                        report
                            .removed_paths
                            .iter()
                            .map(|p| format!("removed {}", p.display())),
                    );
                    if lines.is_empty() {
                        lines.push("nothing to restore".into());
                    }
                    Ev::Info(lines)
                }
                Err(crate::manifest::ManifestError::ManifestNotFound { .. }) => {
                    Ev::Info(vec!["nothing to roll back".into()])
                }
                Err(e) => Ev::Failed(e.to_string()),
            });
        }
    }
}

/// `name  source [*]` lines as aligned rows: a filled dot and "active" for the current one.
fn connection_rows(lines: &[String]) -> Vec<String> {
    let rows: Vec<(String, String, bool)> = lines
        .iter()
        .map(|line| {
            let active = line.ends_with(" *");
            let line = line.trim_end_matches(" *");
            let (name, source) = line.split_once("  ").unwrap_or((line, ""));
            (name.to_string(), source.trim().to_string(), active)
        })
        .collect();
    let width = rows.iter().map(|(n, ..)| n.len()).max().unwrap_or(0);
    rows.into_iter()
        .map(|(name, source, active)| {
            let dot = if active { "●" } else { "○" };
            let tail = if active { "  · active" } else { "" };
            format!("{dot} {name:<width$}  {source}{tail}")
        })
        .collect()
}

fn saved_prompt_history(directory: &std::path::Path) -> Vec<String> {
    use std::{cmp::Reverse, collections::BinaryHeap, io::Read, time::UNIX_EPOCH};

    const FILES: usize = 50;
    const MAX_BYTES: u64 = 1_048_576;
    const PROMPTS: usize = 200;
    // shortcut: skips files/prompts above these caps, upgrade to bounded streaming JSON parsing.
    const PROMPT_BYTES: usize = 8_192;

    #[derive(serde::Deserialize)]
    struct SavedPrompts {
        messages: Vec<crate::agent::Message>,
    }

    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut newest = BinaryHeap::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|file_type| file_type.is_file()) {
            continue;
        }
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .unwrap_or(UNIX_EPOCH);
        let candidate = Reverse((modified, path));
        if newest.len() < FILES {
            newest.push(candidate);
        } else if newest.peek().is_some_and(|oldest| candidate < *oldest) {
            newest.pop();
            newest.push(candidate);
        }
    }
    let mut files = newest.into_vec();
    files.sort_by_key(|entry| std::cmp::Reverse(entry.0 .0));

    let mut prompts = Vec::new();
    for Reverse((_, path)) in files {
        let Ok(file) = std::fs::File::open(path) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file.take(MAX_BYTES + 1).read_to_end(&mut bytes).is_err()
            || bytes.len() as u64 > MAX_BYTES
        {
            continue;
        }
        let Ok(saved) = serde_json::from_slice::<SavedPrompts>(&bytes) else {
            continue;
        };
        prompts.extend(
            saved
                .messages
                .iter()
                .rev()
                .filter(|message| {
                    message.role == crate::agent::Role::User
                        && message.tool_call_id.is_none()
                        && message.content.len() <= PROMPT_BYTES
                })
                .map(|message| message.content.clone()),
        );
        prompts.truncate(PROMPTS);
        if prompts.len() == PROMPTS {
            break;
        }
    }
    prompts
}

#[cfg(test)]
mod connection_tests {
    #[test]
    fn connection_rows_align_and_mark_the_active_account() {
        let rows = super::connection_rows(&["nim  stored *".into(), "openrouter  missing".into()]);
        assert_eq!(
            rows,
            vec!["● nim         stored  · active", "○ openrouter  missing"]
        );
    }
}

#[cfg(test)]
mod prompt_history_tests {
    #[test]
    fn saved_prompt_history_keeps_complete_bounded_prompts() {
        let root = tempfile::tempdir().unwrap();
        let long = "x".repeat(600);
        let oversized = "y".repeat(9_000);
        crate::conversation::save(
            root.path(),
            "history",
            "first prompt",
            &[
                crate::agent::Message::user("first prompt"),
                crate::agent::Message::assistant("answer", Vec::new()),
                crate::agent::Message::user(long.clone()),
                crate::agent::Message::user(oversized),
            ],
        )
        .unwrap();
        let directory = crate::state::dir(root.path()).join("conversations");
        let prompts = super::saved_prompt_history(&directory);
        assert_eq!(prompts.len(), 2);
        assert_eq!(prompts[0], long);
        assert!(prompts.contains(&"first prompt".to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn saved_prompt_history_skips_symlinked_files() {
        let root = tempfile::tempdir().unwrap();
        crate::conversation::save(
            root.path(),
            "real",
            "actual prompt",
            &[crate::agent::Message::user("actual prompt")],
        )
        .unwrap();
        let directory = crate::state::dir(root.path()).join("conversations");
        std::os::unix::fs::symlink(directory.join("real.json"), directory.join("link.json"))
            .unwrap();
        assert_eq!(
            super::saved_prompt_history(&directory),
            vec!["actual prompt"]
        );
    }
}

#[cfg(test)]
#[test]
fn fork_by_id_replays_selected_session_before_confirmation() {
    use clap::Parser;
    let dir = tempfile::tempdir().unwrap();
    crate::conversation::save(
        dir.path(),
        "selected",
        "selected",
        &[crate::agent::Message::user("selected prompt")],
    )
    .unwrap();
    let mut session = Session::new(
        dir.path().to_owned(),
        crate::Config::default(),
        Profile::Ask,
        Box::new(crate::agent::ScriptedModel::new(vec![])),
        crate::tools::registry(dir.path().to_owned(), false),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    handle(
        &mut session,
        &Cli::parse_from(["devcode"]),
        Cmd::Fork("selected".into()),
        &tx,
    );
    assert!(
        matches!(rx.try_recv(),Ok(Ev::Resumed(messages,_)) if messages[0].content=="selected prompt")
    );
    assert!(matches!(rx.try_recv(),Ok(Ev::Forked(id)) if id!="selected"));
}
