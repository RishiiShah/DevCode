//! Worker events and run progress.
use super::composer::format_user_with_images;
use super::statusline::git_branch;
use super::{plural, tokens, Action, App, Item, Modal, PickKind, Status, CONFIRM_CHOICES};
use crate::agent::{ExitReason, LoopResult, ProgressEvent};
use crate::tui::worker::{Cmd, Ev};
use std::time::Instant;

impl App {
    pub fn on_event(&mut self, ev: Ev) {
        match ev {
            Ev::Progress(p) => self.on_progress(p),
            Ev::PromptText(text) => self.pending_prompt.push_str(&text),
            Ev::NeedInput => {
                let text = std::mem::take(&mut self.pending_prompt);
                let modal = classify_prompt(text);
                // Enter must not run a risky command by default; edits and dev servers start on Yes.
                self.approval_choice = match &modal {
                    Modal::Confirm { text, .. } if !text.contains("long-running") => {
                        CONFIRM_CHOICES.len() - 1
                    }
                    _ => 0,
                };
                self.modal = Some(modal);
            }
            Ev::Diff(result) => match result {
                Ok(text) => self.modal = Some(Modal::Diff { text, scroll: 0 }),
                Err(error) => self.items.push(Item::Error(error)),
            },
            Ev::PromptHistory(items) => {
                self.fill_picker(PickKind::PromptHistory, items, "no saved prompts found")
            }
            Ev::FileMentions(items) => {
                self.fill_picker(PickKind::FileMention, items, "no workspace files found")
            }
            Ev::Forked(id) => self
                .items
                .push(Item::Info(format!("forked conversation {id}"))),
            Ev::Tree(rows) => {
                let open = matches!(
                    self.modal,
                    Some(Modal::Picker {
                        kind: PickKind::Tree,
                        ..
                    })
                );
                if rows.is_empty() {
                    if open {
                        self.modal = None;
                    }
                    self.items
                        .push(Item::Info("no saved conversation branches yet".into()));
                } else if let Some(Modal::Picker { items, loading, .. }) =
                    self.modal.as_mut().filter(|_| open)
                {
                    *items = rows.iter().map(|(label, _)| label.clone()).collect();
                    *loading = false;
                } else {
                    self.modal = Some(Modal::picker(
                        PickKind::Tree,
                        rows.iter().map(|(label, _)| label.clone()).collect(),
                        false,
                    ));
                }
                self.tree_items = rows;
            }
            Ev::RewindPoints(points) => {
                if points.is_empty() {
                    self.pending_rewind_turn = None;
                    self.modal = None;
                    self.items.push(Item::Info(
                        "no prompts to rewind in this conversation".into(),
                    ));
                } else if let Some(turn) = self.pending_rewind_turn.take() {
                    if let Some(point) = points.iter().find(|p| p.turn == turn) {
                        self.open_rewind_mode(point.turn, point.has_file_edits);
                    } else {
                        self.modal = None;
                        self.items.push(Item::Error(format!(
                            "turn {turn} out of range (1..={})",
                            points.len()
                        )));
                    }
                } else {
                    let labels: Vec<String> =
                        points.iter().rev().map(format_rewind_point_label).collect();
                    self.modal = Some(Modal::picker(PickKind::Rewind, labels, false));
                }
                self.rewind_points = points;
            }
            Ev::Rewound(outcome) => {
                self.on_resumed(&outcome.messages, &outcome.tool_results);
                self.set_input(outcome.prompt);
                self.pending_images = outcome.images;
                let mut notes = Vec::new();
                if let Some(fork_id) = outcome.forked_id {
                    notes.push(format!("branched to conversation {fork_id}"));
                } else {
                    notes.push("rewound conversation".into());
                }
                if outcome.rolled_back_files > 0 {
                    notes.push(format!(
                        "restored {}",
                        plural(outcome.rolled_back_files, "file", "files")
                    ));
                }
                self.items.push(Item::Info(notes.join(" · ")));
            }
            Ev::Shell(result) => {
                self.status = Status::Idle;
                self.started = None;
                self.pending_prompt.clear();
                match result {
                    Ok(output) => self
                        .items
                        .extend(output.lines().map(|line| Item::Info(line.into()))),
                    Err(error) => self.items.push(Item::Error(error)),
                }
            }
            Ev::Done(result) => self.on_done(*result),
            Ev::Processes(count) => self.bg_processes = count,
            Ev::Failed(message) => {
                self.pending_connect = None;
                self.status = Status::Idle;
                self.tool_since = None;
                self.thinking_since = None;
                self.pending_prompt.clear();
                if let Some((draft, images, user_idx)) = self.last_submitted.take() {
                    let preflight_no_progress = self.items.len() == user_idx + 1
                        && matches!(self.items.get(user_idx), Some(Item::User(_)));
                    if preflight_no_progress
                        && (!images.is_empty()
                            || message.contains("does not support image attachments"))
                        && self.input.is_empty()
                        && self.pending_images.is_empty()
                    {
                        self.items.pop();
                        self.cursor = draft.chars().count();
                        self.input = draft;
                        self.pending_images = images;
                    }
                }
                self.items.push(Item::Error(hint_for(&message)));
            }
            Ev::Info(lines) => {
                for line in lines {
                    self.items.push(Item::Info(line));
                }
            }
            Ev::Provider(label, window, source) => {
                self.context_window = window;
                self.context_source = source;
                self.context_used = 0;
                self.context_estimated = false;
                self.models.clear();
                self.items.push(Item::Info(format!("now using {label}")));
                self.provider = label;
                if let Some(name) = self.pending_connect.take() {
                    let name = if name.is_empty() {
                        self.provider
                            .split(" · ")
                            .next()
                            .unwrap_or(&self.provider)
                            .to_owned()
                    } else {
                        name
                    };
                    self.modal = Some(Modal::Secret {
                        name: Some(name),
                        input: String::new(),
                    });
                }
            }
            Ev::ContextWindow(window, source) => {
                self.context_window = window;
                self.context_source = source;
            }
            Ev::Efforts(levels) => {
                if matches!(
                    self.modal,
                    Some(Modal::Picker {
                        kind: PickKind::Effort,
                        ..
                    })
                ) {
                    if levels.is_empty() {
                        self.modal = None;
                        self.items.push(Item::Info(
                            "this model has no selectable reasoning effort".into(),
                        ));
                    } else if let Some(Modal::Picker { items, loading, .. }) = &mut self.modal {
                        *items = std::iter::once("default".to_string())
                            .chain(levels)
                            .collect();
                        *loading = false;
                    }
                    self.focus_current();
                }
            }
            Ev::Models(result) => self.on_models(result),
            Ev::Connections(rows) => {
                let mut names = Vec::new();
                for row in rows {
                    let row = row.trim_start_matches(['●', '○']).trim();
                    let mut columns = row.split_whitespace();
                    let Some(name) = columns.next() else {
                        continue;
                    };
                    let Some(source) = columns.next() else {
                        continue;
                    };
                    if source == "missing" {
                        continue;
                    }
                    let connector = crate::credentials::connector_of(name);
                    if crate::config::preset(connector).is_some()
                        && !names
                            .iter()
                            .any(|item: &String| item.starts_with(&format!("{connector}  ·")))
                    {
                        names.push(format!("{connector}  · {source}"));
                    }
                }
                if names.is_empty() {
                    self.items.push(Item::Info("no connected providers".into()));
                } else {
                    self.modal = Some(Modal::picker(PickKind::Connection, names, false));
                    self.focus_current();
                }
            }
            Ev::Conversations(list) => {
                let open = matches!(
                    self.modal,
                    Some(Modal::Picker {
                        kind: PickKind::Conversation,
                        ..
                    })
                );
                if list.is_empty() {
                    if open {
                        self.modal = None;
                    }
                    self.items
                        .push(Item::Info("no saved conversations in this folder".into()));
                } else if let Some(Modal::Picker { items, loading, .. }) =
                    self.modal.as_mut().filter(|_| open)
                {
                    *items = list.iter().map(|(label, _)| label.clone()).collect();
                    *loading = false;
                }
                self.conversations = list;
            }
            Ev::ConversationDiagnostics(diagnostics) => {
                self.conversation_diagnostics = diagnostics
                    .into_iter()
                    .map(|(_, message)| message)
                    .collect();
                for message in &self.conversation_diagnostics {
                    self.items
                        .push(Item::Info(format!("saved conversation skipped: {message}")));
                }
            }
            Ev::Resumed(messages, tool_results) => self.on_resumed(&messages, &tool_results),
            Ev::Compacted {
                summary,
                estimated_tokens,
            } => {
                self.context_used = estimated_tokens;
                self.context_estimated = true;
                self.items.push(Item::Info(summary));
            }
        }
    }

    /// Loads `items` into the open `kind` picker, or closes it with `empty` when there are none.
    fn fill_picker(&mut self, wanted: PickKind, new_items: Vec<String>, empty: &str) {
        let Some(Modal::Picker {
            kind,
            items,
            loading,
            filter,
            ..
        }) = &mut self.modal
        else {
            return;
        };
        if *kind != wanted {
            return;
        }
        if new_items.is_empty() {
            let filter = std::mem::take(filter);
            self.modal = None;
            if wanted == PickKind::FileMention {
                self.insert_mention(&filter);
            }
            self.items.push(Item::Info(empty.into()));
        } else {
            *items = new_items;
            *loading = false;
        }
    }

    /// Opens the `/resume` picker; the worker fills it with saved conversations.
    pub fn open_resume(&mut self) -> Vec<Action> {
        self.modal = Some(Modal::picker(PickKind::Conversation, Vec::new(), true));
        vec![Action::Send(Cmd::ListConversations)]
    }

    fn on_resumed(
        &mut self,
        messages: &[crate::agent::Message],
        tool_results: &[crate::conversation::SavedToolResult],
    ) {
        use crate::agent::Role;
        self.items.clear();
        self.items.push(Item::Welcome);
        self.expanded_tool = None;
        self.scroll = 0;
        let mut prompts = 0;
        let result_count = messages
            .iter()
            .filter(|message| {
                matches!(message.role, Role::Tool)
                    || (message.role == Role::User && message.tool_call_id.is_some())
            })
            .count();
        let result_start = result_count.saturating_sub(tool_results.len());
        let mut result_index = 0usize;
        for message in messages {
            match message.role {
                Role::User
                    if message.tool_call_id.is_none()
                        && crate::agent::loop_runner::is_harness_nudge(message) => {}
                Role::User if message.tool_call_id.is_none() => {
                    prompts += 1;
                    self.items.push(Item::User(format_user_with_images(
                        &message.content,
                        &message.images,
                    )));
                }
                Role::Assistant => {
                    if !message.content.trim().is_empty() {
                        self.items.push(Item::Assistant(message.content.clone()));
                    }
                    for call in &message.tool_calls {
                        self.items.push(Item::Tool {
                            name: call.name.clone(),
                            summary: crate::agent::loop_runner::call_summary(&call.arguments),
                        });
                    }
                }
                Role::Tool | Role::User => {
                    let saved = result_index
                        .checked_sub(result_start)
                        .and_then(|index| tool_results.get(index));
                    result_index += 1;
                    let first = saved.map_or_else(
                        || message.content.lines().next().unwrap_or("").to_string(),
                        |result| result.preview.clone(),
                    );
                    let ok = saved.map_or_else(
                        || !first.to_ascii_lowercase().starts_with("error"),
                        |result| result.ok,
                    );
                    self.items.push(Item::ToolResult {
                        ok,
                        preview: first,
                        diff: saved.and_then(|result| result.diff.clone()),
                    });
                }
                _ => {}
            }
        }
        self.items.push(Item::Note(format!(
            "Resumed conversation · {} restored. New messages below.",
            plural(prompts, "prompt", "prompts")
        )));
    }

    fn on_models(&mut self, result: Result<Vec<String>, String>) {
        let picker_open = matches!(
            self.modal,
            Some(Modal::Picker {
                kind: PickKind::Model,
                ..
            })
        );
        match result {
            Ok(list) => {
                // Hide embeddings, rerankers and guard models even if a provider lists them.
                let list: Vec<String> = list
                    .into_iter()
                    .filter(|id| crate::model_catalog::is_chat_model(id))
                    .collect();
                self.models = list.clone();
                if let Some(Modal::Picker {
                    kind: PickKind::Model,
                    items,
                    loading,
                    ..
                }) = &mut self.modal
                {
                    *items = list;
                    *loading = false;
                }
                self.focus_current();
            }
            Err(message) => {
                if picker_open {
                    if !self.models.is_empty() {
                        if let Some(Modal::Picker {
                            kind: PickKind::Model,
                            items,
                            loading,
                            ..
                        }) = &mut self.modal
                        {
                            *items = self.models.clone();
                            *loading = false;
                        }
                        self.focus_current();
                        self.items.push(Item::Info(format!(
                            "provider model refresh failed ({message}); showing cached models"
                        )));
                    } else {
                        self.modal = None;
                        self.items.push(Item::Error(format!(
                            "cannot list models: {message}. Use /model ID to set one directly."
                        )));
                    }
                } else {
                    self.items.push(Item::Info(format!(
                        "model list unavailable ({message}). Run /model to retry."
                    )));
                }
            }
        }
    }

    /// Cumulative text replaces the current step item; a delta appends.
    fn merge_step_text(&mut self, text: String, reasoning: bool) {
        if text.is_empty() {
            return;
        }
        let slot = if reasoning {
            self.step_reasoning
        } else {
            self.step_text
        };
        let open = slot.filter(|&i| {
            self.items.get(i + 1..).is_some_and(|after| {
                !after.iter().any(|item| {
                    matches!(
                        item,
                        Item::User(_) | Item::Tool { .. } | Item::ToolResult { .. }
                    )
                })
            })
        });
        if let Some(item) = open.and_then(|i| self.items.get_mut(i)) {
            match (item, reasoning) {
                (Item::Reasoning(last), true) | (Item::Assistant(last), false) => {
                    if text.starts_with(last.as_str()) {
                        *last = text;
                    } else if !last.ends_with(&text) {
                        last.push_str(&text);
                    }
                    return;
                }
                _ => {}
            }
        }
        let index = Some(self.items.len());
        if reasoning {
            self.items.push(Item::Reasoning(text));
            self.step_reasoning = index;
        } else {
            self.items.push(Item::Assistant(text));
            self.step_text = index;
        }
    }

    fn on_progress(&mut self, p: ProgressEvent) {
        match p {
            ProgressEvent::Thinking { step } => {
                self.status = Status::Working { step };
                self.tool_since = None;
                self.step_text = None;
                self.step_reasoning = None;
                self.thinking_since = None;
            }
            ProgressEvent::ModelFallback { model } => {
                self.items.push(Item::Info(format!(
                    "using configured fallback model {model}"
                )));
            }
            ProgressEvent::Reasoning { text } => {
                self.thinking_since.get_or_insert_with(Instant::now);
                self.merge_step_text(text, true);
            }
            ProgressEvent::Assistant { text } => {
                self.thinking_since = None;
                self.merge_step_text(text, false);
            }
            ProgressEvent::ToolCall { name, summary } => {
                self.thinking_since = None;
                self.tool_since = Some((name.clone(), Instant::now()));
                self.items.push(Item::Tool { name, summary })
            }
            ProgressEvent::ToolArguments { name, .. } => {
                self.thinking_since = None;
                if self.tool_since.as_ref().is_none_or(|(old, _)| old != &name) {
                    self.tool_since = Some((name, Instant::now()));
                }
            }
            ProgressEvent::ToolResult {
                name: tool_name,
                ok,
                preview,
                diff,
                ..
            } => {
                self.tool_since = None;
                // Pairs each result with the oldest unpaired tool call in the active batch.
                let zone_start = self
                    .items
                    .iter()
                    .rposition(|item| {
                        !matches!(
                            item,
                            Item::Tool { .. }
                                | Item::ToolResult { .. }
                                | Item::Info(_)
                                | Item::Note(_)
                        )
                    })
                    .map_or(0, |idx| idx + 1);
                let is_unpaired = |t: usize| {
                    for item in &self.items[t + 1..] {
                        match item {
                            Item::ToolResult { .. } => return false,
                            Item::Tool { .. } => return true,
                            Item::Info(_) | Item::Note(_) => continue,
                            _ => return true,
                        }
                    }
                    true
                };
                let unpaired: Vec<(usize, &str)> = self.items[zone_start..]
                    .iter()
                    .enumerate()
                    .filter_map(|(offset, item)| match item {
                        Item::Tool { name, .. } => {
                            let idx = zone_start + offset;
                            is_unpaired(idx).then_some((idx, name.as_str()))
                        }
                        _ => None,
                    })
                    .collect();
                let card = unpaired
                    .iter()
                    .find(|(_, name)| *name == tool_name)
                    .or_else(|| unpaired.first())
                    .map(|(idx, _)| *idx);
                let result = Item::ToolResult { ok, preview, diff };
                match card {
                    Some(t) => {
                        self.items.insert(t + 1, result);
                        if let Some(exp) = &mut self.expanded_tool {
                            if t < *exp {
                                *exp += 1;
                            }
                        }
                    }
                    None => self.items.push(result),
                }
            }
            ProgressEvent::Steered { text } => {
                if let Some(at) = self.queued.iter().position(|q| *q == text) {
                    self.queued.remove(at);
                } else if self.input == text {
                    // Esc took the message back after the run had read it.
                    self.set_input(String::new());
                }
                self.items.push(Item::User(text));
            }
            ProgressEvent::Retry { attempt, max, .. } => {
                // The failed attempt's streamed text is void; the retry streams the step again.
                if let Some(start) = [self.step_reasoning, self.step_text]
                    .into_iter()
                    .flatten()
                    .min()
                {
                    self.items.truncate(start.min(self.items.len()));
                }
                self.step_text = None;
                self.step_reasoning = None;
                self.thinking_since = None;
                self.items.push(Item::Info(format!(
                    "connection lost; retrying ({attempt}/{max})"
                )));
            }
            ProgressEvent::Usage { input, output } => {
                // Run totals are cumulative; active context is the latest request only.
                let step_in = input.saturating_sub(self.run_in);
                let step_out = output.saturating_sub(self.run_out);
                if step_in > 0 || step_out > 0 {
                    self.context_used = step_in.saturating_add(step_out);
                    self.context_estimated = false;
                }
                self.run_in = input;
                self.run_out = output;
            }
            ProgressEvent::UsageDetail(req) => {
                self.last_request_usage = Some(*req);
            }
            ProgressEvent::ContextEstimate { tokens } => {
                self.context_used = tokens;
                self.context_estimated = true;
            }
            ProgressEvent::Compacted {
                before_tokens,
                after_tokens,
            } => {
                self.context_used = after_tokens;
                self.context_estimated = true;
                self.items.push(Item::Info(format!(
                    "compacted context (~{} -> ~{} tokens)",
                    tokens(before_tokens),
                    tokens(after_tokens)
                )));
            }
        }
    }

    fn on_done(&mut self, result: LoopResult) {
        self.last_submitted = None;
        self.status = Status::Idle;
        self.branch = git_branch();
        self.tool_since = None;
        self.thinking_since = None;
        self.quit_armed = false;
        self.pending_prompt.clear();
        self.total_in += result.total_input_tokens;
        self.total_out += result.total_output_tokens;
        self.usage.merge(&result.usage);
        if let Some(last) = &result.last_request_usage {
            self.last_request_usage = Some(last.clone());
        }
        self.run_in = 0;
        self.run_out = 0;
        let changed = result
            .summary
            .as_ref()
            .is_some_and(|s| s.files_edited > 0 || s.files_changed_by_commands > 0);
        if let Some(v) = result.verification.as_ref().filter(|_| changed) {
            let v = v.trim_start_matches("Verification Summary:").trim();
            for line in v.lines().filter(|l| !l.trim().is_empty()) {
                self.items.push(Item::Note(line.trim().to_string()));
            }
        }
        if let Some(s) = &result.summary {
            let mut parts = vec![
                plural(s.steps, "step", "steps"),
                format!(
                    "{} in / {} out tokens",
                    tokens(s.tokens_in),
                    tokens(s.tokens_out)
                ),
            ];
            let counts = [
                (s.files_edited, "file edited", "files edited"),
                (s.tests_changed, "test file changed", "test files changed"),
                (
                    s.files_changed_by_commands,
                    "file changed by commands",
                    "files changed by commands",
                ),
                (s.files_outside_scope, "outside scope", "outside scope"),
                (
                    s.dependencies_added,
                    "dependency added",
                    "dependencies added",
                ),
            ];
            parts.extend(
                counts
                    .iter()
                    .filter(|(n, ..)| *n > 0)
                    .map(|&(n, one, many)| plural(n, one, many)),
            );
            self.items.push(Item::Note(parts.join(" · ")));
        }
        if let Some((path, count)) = &result.no_progress {
            self.items.push(Item::Error(format!(
                "no progress: {path} repeated {count} times"
            )));
        }
        match result.exit_reason {
            ExitReason::Completed | ExitReason::NoProgress => {}
            ExitReason::Cancelled => self.items.push(Item::Info(
                "cancelled (completed edits stay; /rollback undoes them)".into(),
            )),
            ExitReason::RateLimited => self.items.push(Item::Error(format!(
                "rate limited after {} steps; try again shortly",
                result.steps
            ))),
            ExitReason::BudgetExceeded => self.items.push(Item::Error(format!(
                "budget exceeded after {} steps (cost: {})",
                result.steps,
                result.usage.format_cost()
            ))),
            other => self
                .items
                .push(Item::Error(format!("stopped early: {other:?}"))),
        }
    }
}

/// Picks the modal for question text that the approval code wrote before blocking on input.
pub fn classify_prompt(text: String) -> Modal {
    if text.contains("[a]lways") {
        Modal::Approve { text, scroll: 0 }
    } else if text.contains("[y]es / [n]o") {
        Modal::Confirm { text, scroll: 0 }
    } else {
        Modal::Text {
            text,
            input: String::new(),
        }
    }
}

fn hint_for(message: &str) -> String {
    let message = &message.replace("model error: model error: ", "model error: ");
    if message.contains("devcode auth login") {
        format!("{message}. Run /connect or devcode auth login.")
    } else if message.contains("provider.model is missing") {
        format!("{message}. Run /provider to choose a provider, then /connect.")
    } else if message.contains("HTTP 401") || message.contains("HTTP 403") {
        format!("{message}. The key was rejected; run /connect to store a new one.")
    } else if message.contains("no API key")
        || message.contains("API key") && message.contains("not set")
    {
        format!("{message}. Run /connect to store a key.")
    } else {
        message.to_string()
    }
}

fn format_rewind_point_label(point: &crate::RewindPoint) -> String {
    let flat: String = point
        .prompt
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut preview = String::new();
    let mut chars = flat.chars();
    for ch in chars.by_ref().take(60) {
        preview.push(ch);
    }
    if chars.next().is_some() {
        preview.push('…');
    }
    if preview.is_empty() && !point.images.is_empty() {
        preview = "(image prompt)".to_owned();
    }
    let mut tags = Vec::new();
    if !point.images.is_empty() {
        tags.push(format!(
            "[{} {}]",
            point.images.len(),
            if point.images.len() == 1 {
                "image"
            } else {
                "images"
            }
        ));
    }
    if point.has_file_edits {
        tags.push("[edits]".to_owned());
    }
    if tags.is_empty() {
        format!("{}. {preview}", point.turn)
    } else {
        format!("{}. {preview} {}", point.turn, tags.join(" "))
    }
}

#[cfg(test)]
fn assistant_bubble_texts(items: &[Item]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|i| match i {
            Item::Assistant(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::tests::{app, key, type_str};
    use crate::Profile;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn unverified_result_keeps_corrective_command_visible() {
        let mut a = app();
        a.on_event(Ev::Done(Box::new(crate::agent::LoopResult {
            exit_reason: ExitReason::Completed,
            steps: 1,
            total_input_tokens: 0,
            total_output_tokens: 0,
            usage: Default::default(),
            last_request_usage: None,
            compactions: 0,
            messages: Vec::new(),
            full_messages: None,
            summary: Some(crate::discipline::TaskSummary {
                files_edited: 1,
                ..Default::default()
            }),
            verification: Some("Verification Summary: UNVERIFIED. No test command is configured. Review `cargo test`.".into()),
            verification_outcome: crate::agent::VerificationOutcome::Unverified,
            policy_rejected: false,
            no_progress: None,
            fallback_models: Vec::new(),
        })));
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Note(s) if s.contains("`cargo test`"))));
    }

    #[test]
    fn done_records_summary_and_tokens() {
        use crate::agent::LoopResult;
        let mut a = app();
        a.on_event(Ev::Done(Box::new(LoopResult {
            exit_reason: ExitReason::StepLimitExceeded,
            steps: 3,
            total_input_tokens: 10,
            total_output_tokens: 4,
            usage: Default::default(),
            last_request_usage: None,
            compactions: 0,
            messages: Vec::new(),
            full_messages: None,
            summary: Some(crate::discipline::TaskSummary {
                steps: 3,
                tokens_in: 10,
                tokens_out: 4,
                files_edited: 1,
                ..Default::default()
            }),
            verification: Some("Verification Summary: ok\n".into()),
            verification_outcome: crate::agent::VerificationOutcome::NotApplicable,
            policy_rejected: false,
            no_progress: None,
            fallback_models: Vec::new(),
        })));
        assert_eq!((a.total_in, a.total_out), (10, 4));
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Error(e) if e.contains("stopped early"))));
        assert!(a.items.contains(&Item::Note("ok".into())));
        assert!(a.items.contains(&Item::Note(
            "3 steps · 10 in / 4 out tokens · 1 file edited".into()
        )));
    }

    #[test]
    fn missing_key_error_explains_connector_and_drops_double_prefix() {
        let mut a = app();
        a.on_event(Ev::Failed(
            "model error: model error: run `devcode auth login NAME` or set NVIDIA_API_KEY".into(),
        ));
        let Some(Item::Error(text)) = a.items.last() else {
            panic!("expected error item")
        };
        assert!(!text.contains("model error: model error"));
        assert!(text.contains("/connect"));
        assert!(text.contains("devcode auth login"));
    }

    #[test]
    fn resume_picker_lists_conversations_and_replays_the_chosen_one() {
        use crate::agent::{Message, ToolCall};
        let mut a = app();
        let actions = a.on_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        drop(actions);
        a.input = "/resume".into();
        a.cursor = a.input.len();
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::ListConversations)]
        ));
        a.on_event(Ev::Conversations(vec![
            ("fix the bug  · 2m ago · 1 prompt".into(), "id-new".into()),
            ("old work  · 3d ago · 4 prompts".into(), "id-old".into()),
        ]));
        type_str(&mut a, "old");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::Resume(id))] if id == "id-old"));

        a.on_event(Ev::Resumed(
            vec![
                Message::user("old work"),
                Message::assistant(
                    "reading",
                    vec![ToolCall {
                        id: "1".into(),
                        thought_signature: None,
                        name: "read_file".into(),
                        arguments: r#"{"path":"a.rs"}"#.into(),
                    }],
                ),
                Message::tool("fn main() {}", "1"),
                Message::nudge("Verification blocked: run the tests."),
                Message::assistant("done", Vec::new()),
                Message::user("Format error: invalid date in parser.rs, fix it"),
            ],
            vec![crate::conversation::SavedToolResult {
                name: "read_file".into(),
                ok: true,
                preview: "fn main() {}".into(),
                diff: Some("+fn main() {}".into()),
            }],
        ));
        assert!(matches!(a.items.first(), Some(Item::Welcome)));
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::User(t) if t == "old work")));
        assert!(a.items.iter().any(
            |i| matches!(i, Item::ToolResult { diff: Some(diff), .. } if diff == "+fn main() {}")
        ));
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Tool { name, summary } if name == "read_file" && summary == "a.rs")));
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Assistant(t) if t == "done")));
        assert!(
            matches!(a.items.last(), Some(Item::Note(t)) if t == "Resumed conversation · 2 prompts restored. New messages below.")
        );
    }

    #[test]
    fn resume_with_nothing_saved_says_so() {
        let mut a = app();
        let _ = a.open_resume();
        a.on_event(Ev::Conversations(Vec::new()));
        assert!(a.modal.is_none());
        assert!(matches!(a.items.last(), Some(Item::Info(t)) if t.contains("no saved")));
    }

    #[test]
    fn resume_picker_retains_corrupt_conversation_diagnostics() {
        let mut a = app();
        a.modal = Some(Modal::Picker {
            kind: PickKind::Conversation,
            items: Vec::new(),
            filter: String::new(),
            selected: 0,
            loading: true,
        });
        a.on_event(Ev::ConversationDiagnostics(vec![(
            std::path::PathBuf::from("bad.json"),
            "bad.json: parse error".into(),
        )]));
        assert_eq!(a.conversation_diagnostics, ["bad.json: parse error"]);
        assert!(a
            .items
            .iter()
            .any(|item| matches!(item, Item::Info(text) if text.contains("parse error"))));
    }

    #[test]
    fn model_list_failure_closes_picker_with_hint() {
        let mut a = app();
        type_str(&mut a, "/model");
        a.on_key(key(KeyCode::Enter));
        a.on_event(Ev::Models(Err("HTTP 401".into())));
        assert!(a.modal.is_none());
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Error(e) if e.contains("/model ID"))));
    }

    #[test]
    fn connect_prefetch_caches_models_without_picker() {
        let mut a = app();
        a.on_event(Ev::Provider(
            "gemini · gemini-3-flash-preview".into(),
            Some(1_000_000),
            Some("built-in catalog"),
        ));
        assert!(a.models.is_empty(), "provider switch clears catalog");
        a.on_event(Ev::Models(Ok(vec![
            "gemini-3-flash-preview".into(),
            "gemini-flash-lite-latest".into(),
        ])));
        assert_eq!(a.models.len(), 2);
        assert!(a.modal.is_none());
    }

    #[test]
    fn model_picker_hides_non_chat_catalog_rows() {
        let mut a = app();
        a.on_event(Ev::Models(Ok(vec![
            "gemini-3-flash-preview".into(),
            "nvidia/embed-qa-4".into(),
            "nvidia/rerank-qa-mistral-4b".into(),
            "nvidia/nemotron-3.5-super-vl-120b-a12b".into(),
        ])));
        assert_eq!(
            a.models,
            [
                "gemini-3-flash-preview",
                "nvidia/nemotron-3.5-super-vl-120b-a12b"
            ]
        );
    }

    #[test]
    fn model_picker_opens_from_cache_then_refreshes() {
        let mut a = app();
        a.models = vec!["cached-a".into(), "cached-b".into()];
        type_str(&mut a, "/model");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(&actions[..], [Action::Send(Cmd::ListModels)]));
        match &a.modal {
            Some(Modal::Picker {
                kind: PickKind::Model,
                items,
                loading: false,
                ..
            }) => assert_eq!(items, &a.models),
            other => panic!("expected cached model picker, got {other:?}"),
        }
    }

    #[test]
    fn background_model_list_failure_is_info_not_hard_error() {
        let mut a = app();
        a.on_event(Ev::Models(Err("run auth login".into())));
        assert!(a.modal.is_none());
        assert!(a.models.is_empty());
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Info(s) if s.contains("model list unavailable"))));
        assert!(!a.items.iter().any(|i| matches!(i, Item::Error(_))));
    }

    #[test]
    fn effort_picker_closes_when_model_has_no_levels() {
        let mut a = app();
        type_str(&mut a, "/effort");
        a.on_key(key(KeyCode::Enter));
        a.on_event(Ev::Efforts(Vec::new()));
        assert!(a.modal.is_none());
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Info(t) if t.contains("no selectable"))));
    }

    #[test]
    fn assistant_progress_burst_appends_into_one_bubble() {
        use crate::agent::ProgressEvent;
        let mut a = app();
        for chunk in ["hel", "lo", ", ", "world"] {
            a.on_event(Ev::Progress(ProgressEvent::Assistant {
                text: chunk.into(),
            }));
        }
        assert_eq!(assistant_bubble_texts(&a.items), vec!["hello, world"]);
    }

    #[test]
    fn assistant_progress_full_text_growth_replaces_last() {
        use crate::agent::ProgressEvent;
        let mut a = app();
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "hel".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "hello".into(),
        }));
        assert_eq!(assistant_bubble_texts(&a.items), vec!["hello"]);
    }

    #[test]
    fn assistant_progress_after_tool_starts_new_bubble() {
        use crate::agent::ProgressEvent;
        let mut a = app();
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "first".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::ToolCall {
            name: "read_file".into(),
            summary: "x".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "second".into(),
        }));
        assert_eq!(assistant_bubble_texts(&a.items), vec!["first", "second"]);
    }

    #[test]
    fn assistant_progress_after_user_starts_new_bubble() {
        let mut a = app();
        a.items.push(Item::User("question".into()));
        a.on_event(Ev::Progress(crate::agent::ProgressEvent::Assistant {
            text: "answer".into(),
        }));
        assert_eq!(assistant_bubble_texts(&a.items), vec!["answer"]);
        a.items.push(Item::User("follow-up".into()));
        a.on_event(Ev::Progress(crate::agent::ProgressEvent::Assistant {
            text: "more".into(),
        }));
        assert_eq!(assistant_bubble_texts(&a.items), vec!["answer", "more"]);
    }

    #[test]
    fn assistant_progress_after_tool_result_starts_new_bubble() {
        use crate::agent::ProgressEvent;
        let mut a = app();
        a.on_event(Ev::Progress(ProgressEvent::Assistant { text: "a".into() }));
        a.on_event(Ev::Progress(ProgressEvent::ToolResult {
            name: "t".into(),
            ok: true,
            preview: "ok".into(),
            diff: None,
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant { text: "b".into() }));
        assert_eq!(assistant_bubble_texts(&a.items), vec!["a", "b"]);
    }

    #[test]
    fn assistant_progress_duplicate_final_is_deduped() {
        use crate::agent::ProgressEvent;
        let mut a = app();
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "hello".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "hello".into(),
        }));
        assert_eq!(assistant_bubble_texts(&a.items), vec!["hello"]);
    }

    #[test]
    fn retry_after_partial_stream_starts_a_new_bubble() {
        use crate::agent::ProgressEvent;
        let mut a = app();
        a.on_event(Ev::Progress(ProgressEvent::Thinking { step: 1 }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "Checking the file.".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Thinking { step: 1 }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "Try".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "Try again".into(),
        }));
        assert_eq!(
            assistant_bubble_texts(&a.items),
            vec!["Checking the file.", "Try again"]
        );
    }

    #[test]
    fn done_after_streamed_assistant_keeps_single_bubble() {
        use crate::agent::{LoopResult, ProgressEvent};
        let mut a = app();
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "done text".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "done text".into(),
        }));
        a.on_event(Ev::Done(Box::new(LoopResult {
            exit_reason: ExitReason::Completed,
            steps: 1,
            total_input_tokens: 1,
            total_output_tokens: 1,
            usage: Default::default(),
            last_request_usage: None,
            compactions: 0,
            messages: Vec::new(),
            full_messages: None,
            summary: None,
            verification: None,
            verification_outcome: crate::agent::VerificationOutcome::NotApplicable,
            policy_rejected: false,
            no_progress: None,
            fallback_models: Vec::new(),
        })));
        assert_eq!(assistant_bubble_texts(&a.items), vec!["done text"]);
    }

    #[test]
    fn startup_setup_hint_replaces_ready_message() {
        let a = App::new(
            Profile::Build,
            "nim · model".into(),
            Some("No API key for nim. Run /connect or /provider.".into()),
        );
        assert!(
            matches!(a.items.as_slice(), [Item::Welcome, Item::Info(t)] if t.contains("/connect"))
        );
    }

    #[test]
    fn startup_without_nim_label_skips_no_provider_init_hint() {
        let a = App::new(Profile::Build, "nim · model".into(), None);
        assert!(!a.items.iter().any(|i| matches!(
            i,
            Item::Info(t) if t.contains("/init nim")
        )));
    }

    #[test]
    fn reasoning_progress_merges_and_done_cancelled_clears_busy() {
        use crate::agent::{LoopResult, ProgressEvent};
        let mut a = app();
        a.status = Status::Working { step: 1 };
        a.on_event(Ev::Progress(ProgressEvent::Thinking { step: 1 }));
        a.on_event(Ev::Progress(ProgressEvent::Reasoning {
            text: "first ".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Reasoning {
            text: "first step".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "answer".into(),
        }));
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Reasoning(t) if t == "first step")));
        assert_eq!(assistant_bubble_texts(&a.items), vec!["answer"]);

        a.on_event(Ev::Done(Box::new(LoopResult {
            exit_reason: ExitReason::Cancelled,
            steps: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            usage: Default::default(),
            last_request_usage: None,
            compactions: 0,
            messages: Vec::new(),
            full_messages: None,
            summary: None,
            verification: None,
            verification_outcome: crate::agent::VerificationOutcome::NotApplicable,
            policy_rejected: false,
            no_progress: None,
            fallback_models: Vec::new(),
        })));
        assert!(!a.is_working());
        assert!(a
            .items
            .iter()
            .any(|i| matches!(i, Item::Info(t) if t.contains("cancelled"))));
    }

    #[test]
    fn tool_timer_and_background_count_follow_events() {
        let mut a = app();
        a.on_event(Ev::Progress(ProgressEvent::ToolCall {
            name: "start_process".into(),
            summary: "npm run dev".into(),
        }));
        assert_eq!(
            a.tool_since.as_ref().map(|(n, _)| n.as_str()),
            Some("start_process")
        );
        a.on_event(Ev::Progress(ProgressEvent::ToolResult {
            ok: true,
            preview: "started proc-1".into(),
            name: "start_process".into(),
            diff: None,
        }));
        assert!(a.tool_since.is_none());
        a.on_event(Ev::Processes(1));
        assert_eq!(a.bg_processes, 1);
    }

    #[test]
    fn late_reasoning_tail_updates_in_place_instead_of_duplicating() {
        let mut a = app();
        a.items.clear();
        a.on_event(Ev::Progress(ProgressEvent::Thinking { step: 1 }));
        a.on_event(Ev::Progress(ProgressEvent::Reasoning {
            text: "plan the ans".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "Hello wor".into(),
        }));
        // Redaction holds back the reasoning tail until the stream ends.
        a.on_event(Ev::Progress(ProgressEvent::Reasoning {
            text: "plan the answer".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "Hello world".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "Hello world".into(),
        }));
        assert_eq!(
            a.items,
            vec![
                Item::Reasoning("plan the answer".into()),
                Item::Assistant("Hello world".into()),
            ]
        );
    }

    #[test]
    fn diff_event_opens_scrollable_modal_and_escape_closes_it() {
        let mut a = app();
        a.on_event(Ev::Diff(Ok("+change".into())));
        assert!(matches!(a.modal, Some(Modal::Diff { scroll: 0, .. })));
        a.on_key(key(KeyCode::Down));
        assert!(matches!(a.modal, Some(Modal::Diff { scroll: 1, .. })));
        a.on_key(key(KeyCode::Esc));
        assert!(a.modal.is_none());
    }

    #[test]
    fn approval_note_between_call_and_result_keeps_result_on_its_card() {
        let mut a = app();
        a.items.clear();
        a.on_event(Ev::Progress(ProgressEvent::ToolCall {
            name: "write_file".into(),
            summary: "src/index.css".into(),
        }));
        a.items.push(Item::Info("edit approved".into()));
        a.on_event(Ev::Progress(ProgressEvent::ToolResult {
            name: "write_file".into(),
            ok: true,
            preview: "Updated src/index.css".into(),
            diff: None,
        }));
        assert!(matches!(a.items[1], Item::ToolResult { .. }));
        assert!(matches!(a.items[2], Item::Info(_)));
    }

    #[test]
    fn parallel_tool_results_pair_with_matching_calls_in_order() {
        let mut a = app();
        a.items.clear();
        for pattern in ["*", "**/README*", "**/*.md"] {
            a.on_event(Ev::Progress(ProgressEvent::ToolCall {
                name: "glob".into(),
                summary: pattern.into(),
            }));
        }
        for file in ["a.rs", "README.md", "README.md"] {
            a.on_event(Ev::Progress(ProgressEvent::ToolResult {
                name: "glob".into(),
                ok: true,
                preview: file.into(),
                diff: None,
            }));
        }
        assert_eq!(a.items.len(), 6);
        assert!(matches!(a.items[0], Item::Tool { .. }));
        assert!(matches!(a.items[1], Item::ToolResult { .. }));
        assert!(matches!(a.items[2], Item::Tool { .. }));
        assert!(matches!(a.items[3], Item::ToolResult { .. }));
        assert!(matches!(a.items[4], Item::Tool { .. }));
        assert!(matches!(a.items[5], Item::ToolResult { .. }));
    }

    #[test]
    fn retry_drops_the_failed_attempts_partial_text() {
        let mut a = app();
        a.items.clear();
        a.on_event(Ev::Progress(ProgressEvent::Thinking { step: 1 }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "Half an ans".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Retry {
            attempt: 1,
            max: 3,
            reason: "Connection reset by peer".into(),
        }));
        a.on_event(Ev::Progress(ProgressEvent::Assistant {
            text: "Full answer".into(),
        }));
        assert_eq!(
            a.items,
            vec![
                Item::Info("connection lost; retrying (1/3)".into()),
                Item::Assistant("Full answer".into()),
            ]
        );
    }

    #[test]
    fn steered_message_moves_from_queue_into_transcript() {
        let mut a = app();
        a.status = Status::Working { step: 1 };
        type_str(&mut a, "use port 3000");
        a.on_key(key(KeyCode::Enter));
        a.on_event(Ev::Progress(ProgressEvent::Steered {
            text: "use port 3000".into(),
        }));
        assert!(a.queued.is_empty());
        assert_eq!(a.items.last(), Some(&Item::User("use port 3000".into())));
        type_str(&mut a, "oops");
        a.on_key(key(KeyCode::Enter));
        assert!(
            matches!(&a.on_key(key(KeyCode::Esc))[..], [Action::Unsteer(t)] if t == "oops"),
            "Esc takes an unread message back"
        );
        assert_eq!(a.input, "oops");
    }

    #[test]
    fn steer_taken_back_after_the_run_read_it_is_not_sent_twice() {
        let mut a = app();
        a.status = Status::Working { step: 1 };
        let mut take_back_too_late = |edit: &str| {
            type_str(&mut a, "use port 3000");
            a.on_key(key(KeyCode::Enter));
            // The loop reads the message; its event arrives only after the Esc.
            a.on_key(key(KeyCode::Esc));
            type_str(&mut a, edit);
            a.on_event(Ev::Progress(ProgressEvent::Steered {
                text: "use port 3000".into(),
            }));
            assert_eq!(a.items.last(), Some(&Item::User("use port 3000".into())));
            let draft = a.input.clone();
            (draft, a.on_key(key(KeyCode::Enter)).len())
        };
        assert_eq!(take_back_too_late(""), (String::new(), 0));
        // An edited draft is a new message.
        assert_eq!(take_back_too_late("1"), ("use port 30001".into(), 1));
    }

    #[test]
    fn model_list_arriving_selects_the_current_model() {
        let mut a = App::new(Profile::Build, "nim · b/two".into(), None);
        type_str(&mut a, "/model");
        a.on_key(key(KeyCode::Enter));
        a.on_event(Ev::Models(Ok(vec!["a/one".into(), "b/two".into()])));
        assert!(matches!(a.modal, Some(Modal::Picker { selected: 1, .. })));
    }

    #[test]
    fn context_window_refresh_and_estimate_update_status() {
        let mut a = app();
        a.models = vec!["m1".into()];
        a.on_event(Ev::ContextWindow(Some(200_000), Some("provider catalog")));
        assert_eq!(a.context_window, Some(200_000));
        assert_eq!(a.context_source, Some("provider catalog"));
        assert_eq!(a.models, ["m1"], "catalog refresh must not clear models");

        a.on_event(Ev::Progress(ProgressEvent::Usage {
            input: 0,
            output: 0,
        }));
        a.on_event(Ev::Progress(ProgressEvent::ContextEstimate {
            tokens: 20_000,
        }));
        assert_eq!(a.context_left(), Some(90));

        type_str(&mut a, "/status");
        a.on_key(key(KeyCode::Enter));
        let text = format!("{:?}", a.items);
        assert!(
            text.contains("~20.0k of 200.0k used (90% left, est.)"),
            "{text}"
        );
        assert!(text.contains("provider catalog"), "{text}");
    }

    #[test]
    fn unsupported_image_rejection_restores_draft_and_attachments() {
        let mut a = App::new(Profile::Ask, "nim · text-only".into(), None);
        a.attach_image(crate::agent::ImageAttachment {
            media_type: "image/png".into(),
            data: "AQID".into(),
            label: Some("Image #1 (PNG · 3 B)".into()),
        })
        .unwrap();
        type_str(&mut a, "check layout");
        let actions = a.on_key(key(KeyCode::Enter));
        assert!(matches!(
            &actions[..],
            [Action::Send(Cmd::Prompt { images, .. })] if images.len() == 1
        ));
        assert!(a.input.is_empty());
        assert!(a.pending_images.is_empty());

        a.on_event(Ev::Failed(
            "model 'text-only' does not support image attachments".into(),
        ));
        assert_eq!(a.input, "check layout");
        assert_eq!(a.pending_images.len(), 1);
        assert!(
            !a.items.iter().any(|it| matches!(it, Item::User(_))),
            "rejected submission should not leave a phantom user turn: {:?}",
            a.items
        );
        assert!(
            a.items
                .iter()
                .any(|it| matches!(it, Item::Error(e) if e.contains("does not support image attachments"))),
            "{:?}",
            a.items
        );
    }
}
