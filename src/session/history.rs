use super::{Session, TurnSnapshot};
use crate::{agent, conversation, discipline, manifest, model_catalog, DevCodeError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindMode {
    ConversationOnly,
    ConversationAndFiles,
    Fork,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindPoint {
    pub turn: usize,
    pub prompt: String,
    pub images: Vec<agent::ImageAttachment>,
    pub has_file_edits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindOutcome {
    pub prompt: String,
    pub images: Vec<agent::ImageAttachment>,
    pub messages: Vec<agent::Message>,
    pub tool_results: Vec<conversation::SavedToolResult>,
    pub rolled_back_files: usize,
    pub forked_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionReport {
    pub compacted: bool,
    pub before_messages: usize,
    pub after_messages: usize,
    pub before_tokens: u64,
    pub after_tokens: u64,
    pub archive_path: Option<std::path::PathBuf>,
}

pub(super) fn saved_turns_for(
    snapshots: &[TurnSnapshot],
    target_messages: &[agent::Message],
    full_messages: &[agent::Message],
) -> Vec<conversation::SavedTurn> {
    if target_messages.len() == full_messages.len() {
        return snapshots
            .iter()
            .filter(|s| s.msg_index < target_messages.len())
            .map(|s| conversation::SavedTurn {
                msg_index: s.msg_index,
                checkpoint: s.checkpoint.clone(),
                tasks: s.tasks.clone(),
            })
            .collect();
    }
    let mut cursor = 0usize;
    let mut out = Vec::new();
    for s in snapshots {
        let Some(orig) = full_messages.get(s.msg_index) else {
            continue;
        };
        if let Some(rel) = target_messages[cursor..].iter().position(|m| {
            m.role == agent::Role::User
                && m.tool_call_id.is_none()
                && m.content == orig.content
                && m.images == orig.images
        }) {
            let mapped = cursor + rel;
            cursor = mapped + 1;
            out.push(conversation::SavedTurn {
                msg_index: mapped,
                checkpoint: s.checkpoint.clone(),
                tasks: s.tasks.clone(),
            });
        }
    }
    out
}

fn replay_tasks_from_messages(messages: &[agent::Message]) -> discipline::TaskList {
    let mut list = discipline::TaskList::default();
    let mut ok_ids = std::collections::HashSet::new();
    for message in messages {
        if message.role == agent::Role::Tool {
            if let Some(id) = &message.tool_call_id {
                if message.content.starts_with("Tasks updated")
                    || message.content.starts_with("Task list cleared")
                {
                    ok_ids.insert(id.as_str());
                }
            }
        }
    }
    for message in messages {
        if message.role == agent::Role::Assistant {
            for call in &message.tool_calls {
                if call.name == "update_tasks" && ok_ids.contains(call.id.as_str()) {
                    let _ = list.apply_update_json(&call.arguments);
                }
            }
        }
    }
    list
}

fn recover_tool_results(messages: &[agent::Message]) -> Vec<conversation::SavedToolResult> {
    let mut names = std::collections::VecDeque::new();
    let mut results = Vec::new();
    for message in messages {
        match message.role {
            agent::Role::Assistant => {
                names.extend(message.tool_calls.iter().map(|c| c.name.clone()))
            }
            agent::Role::Tool => {
                let preview = message
                    .content
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .take(3)
                    .collect::<Vec<_>>()
                    .join("\n");
                let text = message.content.trim_start().to_ascii_lowercase();
                let failed = text.starts_with("error:")
                    || text.starts_with("error executing tool ")
                    || (text.starts_with("tool '") && text.contains(" disabled in '"))
                    || text.starts_with("run the configured test command first:");
                results.push(conversation::SavedToolResult {
                    name: names.pop_front().unwrap_or_default(),
                    ok: !failed,
                    preview,
                    diff: None,
                });
            }
            _ => {}
        }
    }
    results
}

impl Session {
    /// Manually compacts the current conversation history without an extra model call (`/compact`).
    pub fn compact(&mut self) -> Result<CompactionReport, DevCodeError> {
        if self.history.is_empty() {
            return Ok(CompactionReport {
                compacted: false,
                before_messages: 0,
                after_messages: 0,
                before_tokens: 0,
                after_tokens: 0,
                archive_path: None,
            });
        }
        if self.full_history.is_empty() {
            self.full_history = self.history.clone();
        }
        let archive_turns =
            saved_turns_for(&self.turn_snapshots, &self.full_history, &self.full_history);
        let archive = conversation::save_archive_with_turns(
            &self.root,
            &self.conversation,
            &self.full_history,
            &self.tool_results,
            &archive_turns,
        )
        .map_err(|e| DevCodeError::Config(e.to_string()))?;
        let state = agent::session::session_state(&self.tools)
            .map_err(|e| DevCodeError::Config(e.to_string()))?;
        let diff = state.diff();
        let resolved = self.resolved_model();
        let window = resolved
            .as_ref()
            .map(|m| m.context_window)
            .unwrap_or(model_catalog::DEFAULT_CONTEXT_WINDOW);
        let max_output = resolved.as_ref().map(|m| m.max_output_tokens);
        let reserve = discipline::output_reserve_for(window, max_output);
        let tool_schemas: Vec<_> = self
            .tools
            .schemas()
            .into_iter()
            .filter(|t| self.profile.is_tool_allowed(&t.name))
            .collect();
        let system_prompt = agent::loop_runner::request_prompt(
            self.profile,
            Some(&self.config),
            None,
            &agent::capabilities::access(Some(&self.config), &tool_schemas),
        );
        let tool_schemas_json = serde_json::to_string(&tool_schemas).unwrap_or_default();
        let before_messages = self.history.len();
        let before_tokens = discipline::estimate_message_tokens(&self.history);
        let ctx = discipline::CompactionContext {
            context_window: window,
            active_manifest: state.manifest.as_ref(),
            current_diff: &diff,
            config: &self.config,
            tool_log: &state.log,
        };
        let archive_str = archive.display().to_string();
        let tasks = self.tasks();
        let compacted = discipline::compact_messages_bounded_with_tasks(
            &self.history,
            &ctx,
            &system_prompt,
            &tool_schemas_json,
            reserve,
            Some(&archive_str),
            (!tasks.is_empty()).then_some(&tasks),
        )
        .map_err(DevCodeError::Config)?;
        let after_messages = compacted.len();
        let after_tokens = discipline::estimate_message_tokens(&compacted);
        self.history = compacted;
        let _ = self.save_current(&tasks);
        Ok(CompactionReport {
            compacted: true,
            before_messages,
            after_messages,
            before_tokens,
            after_tokens,
            archive_path: Some(archive),
        })
    }

    /// Forgets the conversation (`/clear`); the next prompt starts a new saved one.
    pub fn clear_history(&mut self) {
        self.history.clear();
        self.full_history.clear();
        self.usage = agent::UsageTotals::default();
        self.last_request_usage = None;
        if let Some(tracker) = self.tools.task_tracker() {
            tracker.replace(discipline::TaskList::default());
        }
        self.conversation = conversation::new_id();
        self.title.clear();
        self.tool_results.clear();
        self.parent_id = None;
        self.branched_at_turn = None;
        self.turn_snapshots.clear();
    }

    /// Saved conversations for this project, newest first.
    pub fn conversations(&self) -> Vec<conversation::Summary> {
        conversation::list(&self.root)
    }

    /// Saved conversation files that failed to load; left untouched for manual recovery.
    pub fn conversation_diagnostics(&self) -> Vec<(std::path::PathBuf, String)> {
        conversation::diagnostics(&self.root)
    }

    /// Continues a saved conversation: its messages become the history of the next prompt.
    /// An empty `id` picks the most recent one.
    pub fn resume(&mut self, id: &str) -> Result<Vec<agent::Message>, DevCodeError> {
        let id = if id.is_empty() {
            self.conversations()
                .first()
                .map(|s| s.id.clone())
                .ok_or_else(|| {
                    let skipped = conversation::skipped_newer(&self.root, None);
                    let skipped = skipped.map(|s| format!("; {s}")).unwrap_or_default();
                    DevCodeError::Config(format!("no saved conversation in this folder{skipped}"))
                })?
        } else {
            id.to_string()
        };
        self.restore_conversation(&id, false)?;
        Ok(self.history.clone())
    }

    /// Unreadable conversations that are newer than the current one.
    pub fn skipped_conversations(&self) -> Option<String> {
        conversation::skipped_newer(&self.root, Some(&self.conversation))
    }

    fn restore_conversation(&mut self, id: &str, fork: bool) -> Result<(), DevCodeError> {
        let mut rec = conversation::load_record(&self.root, id)
            .map_err(|e| DevCodeError::Config(e.to_string()))?;
        agent::loop_runner::close_dangling_tool_calls(&mut rec.messages);
        let archive_path = conversation::archive_path(&self.root, &rec.id);
        let archive = match conversation::load_archive_with_turns(&self.root, &rec.id) {
            Ok(archive) => Some(archive),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(DevCodeError::Config(format!(
                    "cannot recover conversation archive at {}: {error}",
                    archive_path.display()
                )))
            }
        };
        let has_archive = archive.is_some();
        let (full_history, archived_results, archived_turns) =
            archive.unwrap_or_else(|| (rec.messages.clone(), Vec::new(), Vec::new()));
        let tool_results = if archived_results.is_empty() {
            rec.tool_results
        } else {
            archived_results
        };
        let loaded_turns = if !archived_turns.is_empty() {
            archived_turns
        } else if !has_archive {
            rec.turn_boundaries
        } else {
            Vec::new()
        };
        let restored_snapshots: Vec<TurnSnapshot> = if !loaded_turns.is_empty() {
            loaded_turns
                .into_iter()
                .filter(|t| t.msg_index < full_history.len())
                .map(|t| TurnSnapshot {
                    msg_index: t.msg_index,
                    checkpoint: t.checkpoint,
                    tasks: t.tasks,
                })
                .collect()
        } else {
            full_history
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    m.role == agent::Role::User
                        && m.tool_call_id.is_none()
                        && !agent::loop_runner::is_harness_nudge(m)
                })
                .map(|(msg_index, _)| TurnSnapshot {
                    msg_index,
                    checkpoint: None,
                    tasks: None,
                })
                .collect()
        };
        let (id, parent_id, branched_at_turn) = if fork {
            let branch_turn = restored_snapshots.len();
            let fork_turns_main =
                saved_turns_for(&restored_snapshots, &rec.messages, &full_history);
            let fork_id = self.save_fork(&conversation::SaveRecord {
                id: "",
                title: &rec.title,
                messages: &rec.messages,
                tasks: &rec.tasks,
                tool_results: &tool_results,
                parent_id: Some(&rec.id),
                branched_at_turn: Some(branch_turn),
                turn_boundaries: &fork_turns_main,
            })?;
            if has_archive {
                let fork_turns_arch =
                    saved_turns_for(&restored_snapshots, &full_history, &full_history);
                conversation::save_archive_with_turns(
                    &self.root,
                    &fork_id,
                    &full_history,
                    &tool_results,
                    &fork_turns_arch,
                )
                .map_err(|e| DevCodeError::Config(e.to_string()))?;
            }
            (fork_id, Some(rec.id), Some(branch_turn))
        } else {
            (rec.id, rec.parent_id, rec.branched_at_turn)
        };
        self.history = rec.messages;
        self.full_history = full_history;
        if let Some(tracker) = self.tools.task_tracker() {
            tracker.replace(rec.tasks);
        }
        self.conversation = id;
        self.title = rec.title;
        self.tool_results = tool_results;
        self.parent_id = parent_id;
        self.branched_at_turn = branched_at_turn;
        self.turn_snapshots = restored_snapshots;
        self.add_missing_tool_results();
        Ok(())
    }

    pub(super) fn add_missing_tool_results(&mut self) {
        let recovered = recover_tool_results(self.full_history());
        if self.tool_results.len() < recovered.len() {
            self.tool_results
                .extend_from_slice(&recovered[self.tool_results.len()..]);
        }
    }

    /// Saves `record` as a new conversation and returns its fresh id.
    fn save_fork(&self, record: &conversation::SaveRecord) -> Result<String, DevCodeError> {
        loop {
            let id = conversation::new_id();
            let record = conversation::SaveRecord { id: &id, ..*record };
            match conversation::save_record(&self.root, &record, true) {
                Ok(()) => return Ok(id),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(DevCodeError::Config(e.to_string())),
            }
        }
    }

    pub(super) fn current_manifest_checkpoint(&self) -> Option<(String, usize)> {
        let shared = self.tools.context.as_ref()?;
        let ctx = shared.lock().ok()?;
        Some((ctx.session.clone(), ctx.step))
    }

    fn checkpoint_for_turn(&self, turn_idx: usize, cur_sess: &str) -> Option<(String, usize)> {
        if let Some(cp) = self
            .turn_snapshots
            .get(turn_idx)
            .and_then(|s| s.checkpoint.as_ref())
        {
            return Some(cp.clone());
        }
        self.turn_snapshots
            .get(turn_idx..)?
            .iter()
            .filter_map(|s| s.checkpoint.as_ref())
            .find(|(sess, _)| sess == cur_sess)
            .cloned()
    }

    fn tasks_for_turn(&self, turn_idx: usize, prefix: &[agent::Message]) -> discipline::TaskList {
        if let Some(tasks) = self
            .turn_snapshots
            .get(turn_idx)
            .and_then(|s| s.tasks.as_ref())
        {
            return tasks.clone();
        }
        replay_tasks_from_messages(prefix)
    }

    pub fn conversation_tree(&self) -> Vec<(String, String)> {
        conversation::tree_rows(&self.conversations(), &self.conversation)
    }

    pub fn rewind_points(&self) -> Vec<RewindPoint> {
        let source = self.full_history();
        let current_cp = self.current_manifest_checkpoint();
        self.turn_snapshots
            .iter()
            .enumerate()
            .filter_map(|(idx, snap)| {
                let msg = source.get(snap.msg_index)?;
                let has_file_edits = current_cp.as_ref().is_some_and(|(cur_sess, cur_step)| {
                    self.checkpoint_for_turn(idx, cur_sess)
                        .is_some_and(|(cp_sess, cp_step)| {
                            cp_sess == *cur_sess && *cur_step > cp_step
                        })
                });
                Some(RewindPoint {
                    turn: idx + 1,
                    prompt: msg.content.clone(),
                    images: msg.images.clone(),
                    has_file_edits,
                })
            })
            .collect()
    }

    /// Rewinds the active conversation (or forks a new branch) to just before 1-based `turn`.
    pub fn rewind_to(
        &mut self,
        turn: usize,
        mode: RewindMode,
    ) -> Result<RewindOutcome, DevCodeError> {
        let source = self.full_history();
        if turn == 0 || turn > self.turn_snapshots.len() {
            return Err(DevCodeError::Config(format!(
                "turn {turn} out of range (1..={})",
                self.turn_snapshots.len()
            )));
        }
        let cut_idx = self.turn_snapshots[turn - 1].msg_index;
        let prompt = source[cut_idx].content.clone();
        let images = source[cut_idx].images.clone();
        let truncated_full = source[..cut_idx].to_vec();
        let kept_tool_count = truncated_full
            .iter()
            .filter(|m| m.role == agent::Role::Tool)
            .count();
        let kept_results: Vec<conversation::SavedToolResult> =
            if self.tool_results.len() >= kept_tool_count {
                self.tool_results[..kept_tool_count].to_vec()
            } else {
                recover_tool_results(&truncated_full)
            };
        let restored_tasks = self.tasks_for_turn(turn - 1, &truncated_full);

        match mode {
            RewindMode::Fork => {
                let parent = self.conversation.clone();
                let branch_turn = turn - 1;
                let title = if truncated_full.is_empty() {
                    format!("Branch of {}", self.title)
                } else {
                    self.title.clone()
                };
                let next_snapshots = self.turn_snapshots[..branch_turn].to_vec();
                let fork_turns = saved_turns_for(&next_snapshots, &truncated_full, &truncated_full);
                let fork_id = self.save_fork(&conversation::SaveRecord {
                    id: "",
                    title: &title,
                    messages: &truncated_full,
                    tasks: &restored_tasks,
                    tool_results: &kept_results,
                    parent_id: Some(&parent),
                    branched_at_turn: Some(branch_turn),
                    turn_boundaries: &fork_turns,
                })?;
                self.conversation = fork_id.clone();
                self.parent_id = Some(parent);
                self.branched_at_turn = Some(branch_turn);
                self.title = title;
                self.history = truncated_full.clone();
                self.full_history = truncated_full;
                self.tool_results = kept_results;
                self.turn_snapshots = next_snapshots;
                if let Some(tracker) = self.tools.task_tracker() {
                    tracker.replace(restored_tasks);
                }
                Ok(RewindOutcome {
                    prompt,
                    images,
                    messages: self.history.clone(),
                    tool_results: self.resume_tool_results().to_vec(),
                    rolled_back_files: 0,
                    forked_id: Some(fork_id),
                })
            }
            RewindMode::ConversationOnly | RewindMode::ConversationAndFiles => {
                let conv_path = conversation::path(&self.root, &self.conversation)
                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
                let archive_path = conversation::archive_path(&self.root, &self.conversation);
                let archive_exists = archive_path.exists();
                if archive_exists {
                    conversation::load_archive_with_turns(&self.root, &self.conversation).map_err(
                        |e| DevCodeError::Config(format!("failed to verify rewind archive: {e}")),
                    )?;
                }
                let prev_conv = std::fs::read(&conv_path).ok();
                let prev_archive = archive_exists
                    .then(|| std::fs::read(&archive_path).ok())
                    .flatten();
                let next_title = if truncated_full.is_empty() {
                    String::new()
                } else {
                    self.title.clone()
                };
                let next_snapshots = self.turn_snapshots[..turn - 1].to_vec();
                let next_turns = saved_turns_for(&next_snapshots, &truncated_full, &truncated_full);

                // Persist conversation and archive before rolling back workspace files or pruning
                // manifests, so any persistence failure leaves files and manifests untouched.
                conversation::save_record(
                    &self.root,
                    &conversation::SaveRecord {
                        id: &self.conversation,
                        title: &next_title,
                        messages: &truncated_full,
                        tasks: &restored_tasks,
                        tool_results: &kept_results,
                        parent_id: self.parent_id.as_deref(),
                        branched_at_turn: self.branched_at_turn,
                        turn_boundaries: &next_turns,
                    },
                    false,
                )
                .map_err(|e| {
                    DevCodeError::Config(format!("failed to save rewound conversation: {e}"))
                })?;
                if archive_exists {
                    if let Err(e) = conversation::save_archive_with_turns(
                        &self.root,
                        &self.conversation,
                        &truncated_full,
                        &kept_results,
                        &next_turns,
                    ) {
                        let _ = conversation::restore_raw(
                            &self.root,
                            &self.conversation,
                            prev_conv.as_deref(),
                            None,
                        );
                        return Err(DevCodeError::Config(format!(
                            "failed to save rewound archive: {e}"
                        )));
                    }
                }

                let mut rolled_back_files = 0usize;
                if mode == RewindMode::ConversationAndFiles {
                    if let Some((cur_sess, cur_step)) = self.current_manifest_checkpoint() {
                        if let Some((cp_sess, cp_step)) =
                            self.checkpoint_for_turn(turn - 1, &cur_sess)
                        {
                            if cp_sess == cur_sess && cur_step > cp_step {
                                let rollback_res = (|| -> Result<usize, DevCodeError> {
                                    let report =
                                        manifest::rollback(&self.root, &cp_sess, Some(cp_step + 1))
                                            .map_err(|e| DevCodeError::Config(e.to_string()))?;
                                    manifest::prune_manifests_from(
                                        &self.root,
                                        &cp_sess,
                                        cp_step + 1,
                                    )
                                    .map_err(|e| DevCodeError::Config(e.to_string()))?;
                                    if let Some(shared) = &self.tools.context {
                                        if let Ok(mut ctx) = shared.lock() {
                                            ctx.step = cp_step;
                                            ctx.last_diff = None;
                                        }
                                    }
                                    Ok(report.restored_paths.len() + report.removed_paths.len())
                                })();
                                match rollback_res {
                                    Ok(count) => rolled_back_files = count,
                                    Err(err) => {
                                        let _ = conversation::restore_raw(
                                            &self.root,
                                            &self.conversation,
                                            prev_conv.as_deref(),
                                            prev_archive.as_deref(),
                                        );
                                        return Err(err);
                                    }
                                }
                            }
                        }
                    }
                }
                self.history = truncated_full.clone();
                self.full_history = truncated_full;
                self.tool_results = kept_results;
                self.turn_snapshots = next_snapshots;
                self.title = next_title;
                if let Some(tracker) = self.tools.task_tracker() {
                    tracker.replace(restored_tasks);
                }
                Ok(RewindOutcome {
                    prompt,
                    images,
                    messages: self.history.clone(),
                    tool_results: self.resume_tool_results().to_vec(),
                    rolled_back_files,
                    forked_id: None,
                })
            }
        }
    }

    /// Presentation-only historical tool outcomes from the most recent `resume`.
    pub fn resume_tool_results(&self) -> &[conversation::SavedToolResult] {
        let visible = self
            .history
            .iter()
            .filter(|m| m.role == agent::Role::Tool)
            .count();
        &self.tool_results[self.tool_results.len().saturating_sub(visible)..]
    }

    /// Forks a saved conversation, or the active one when `id` is empty, and switches to it.
    pub fn fork(&mut self, id: &str) -> Result<String, DevCodeError> {
        let source_id = if id.is_empty() {
            self.conversation.clone()
        } else {
            id.to_owned()
        };
        self.restore_conversation(&source_id, true)?;
        Ok(self.conversation.clone())
    }
}
