//! Detection of repeated actions that make no progress.
use super::loop_runner::call_summary;
use crate::manifest::blob::hash_bytes;
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActionRecord {
    name: String,
    args: String,
    obs_hash: String,
    tool_ok: bool,
    edit_epoch: usize,
}

pub(super) enum ProgressOutcome {
    Continue(Option<String>),
    Halt(String, usize),
}

#[derive(Default)]
pub(super) struct ProgressTracker {
    edit_epoch: usize,
    identical_streak: usize,
    last_fingerprint: Option<(String, String, String)>,
    prior_reads: HashMap<(String, String), (usize, String)>,
    redundant_unchanged_reads: usize,
    recent: VecDeque<ActionRecord>,
    recovery_attempts: usize,
}

impl ProgressTracker {
    pub(super) fn on_workspace_edit(&mut self) {
        self.edit_epoch += 1;
        self.redundant_unchanged_reads = 0;
        self.last_fingerprint = None;
        self.identical_streak = 0;
    }

    pub(super) fn record(
        &mut self,
        call: &crate::agent::model::ToolCall,
        observation: &str,
        tool_ok: bool,
        max_recoveries: usize,
    ) -> ProgressOutcome {
        let args = canonical_tool_args(&call.name, &call.arguments);
        let obs_hash = hash_bytes(observation.as_bytes());
        let is_read_search = matches!(call.name.as_str(), "read_file" | "glob" | "grep");

        if is_read_search {
            let fp = (call.name.clone(), args.clone(), obs_hash.clone());
            if self.last_fingerprint.as_ref() == Some(&fp) {
                self.identical_streak += 1;
            } else {
                self.identical_streak = 1;
                self.last_fingerprint = Some(fp);
            }
            if self.identical_streak >= 3 {
                let label = format!("{} {}", call.name, call_summary(&call.arguments));
                return ProgressOutcome::Halt(label.trim().to_string(), self.identical_streak);
            }
        } else {
            self.last_fingerprint = None;
            self.identical_streak = 0;
        }

        let mut note = (self.identical_streak == 2).then(|| {
            if tool_ok {
                format!(
                    "Note: repeated identical '{} {}' with unchanged output. Use the prior result or try a different target.",
                    call.name,
                    call_summary(&call.arguments)
                )
            } else {
                format!(
                    "Note: '{} {}' failed identically twice. Check the path or arguments, or change approach.",
                    call.name,
                    call_summary(&call.arguments)
                )
            }
        });

        if tool_ok && is_read_search {
            let key = (call.name.clone(), args.clone());
            if let Some((prev_epoch, prev_obs)) = self.prior_reads.get(&key) {
                if *prev_epoch == self.edit_epoch && *prev_obs == obs_hash {
                    self.redundant_unchanged_reads += 1;
                    if self.redundant_unchanged_reads >= 2 && note.is_none() {
                        note = Some(format!(
                            "Loop detected: repeated unchanged '{} {}' without edits. Apply changes or inspect a different file.",
                            call.name,
                            call_summary(&call.arguments)
                        ));
                    }
                } else {
                    self.redundant_unchanged_reads = 0;
                    self.prior_reads
                        .insert(key, (self.edit_epoch, obs_hash.clone()));
                }
            } else {
                self.redundant_unchanged_reads = 0;
                self.prior_reads
                    .insert(key, (self.edit_epoch, obs_hash.clone()));
            }
        }

        if self.recent.len() >= 16 {
            self.recent.pop_front();
        }
        self.recent.push_back(ActionRecord {
            name: call.name.clone(),
            args,
            obs_hash,
            tool_ok,
            edit_epoch: self.edit_epoch,
        });

        let len = self.recent.len();
        let abab = len >= 4 && {
            let (r0, r1, r2, r3) = (
                &self.recent[len - 4],
                &self.recent[len - 3],
                &self.recent[len - 2],
                &self.recent[len - 1],
            );
            r0 == r2 && r1 == r3 && r0 != r1 && r0.edit_epoch == r3.edit_epoch
        };
        let failing_cmd_repeat = len >= 3 && {
            let (r0, r1, r2) = (
                &self.recent[len - 3],
                &self.recent[len - 2],
                &self.recent[len - 1],
            );
            r0.name == "run_command"
                && r0 == r1
                && r1 == r2
                && (!r0.tool_ok || observation_looks_failed(observation))
        };

        let redundant_reads_stall = self.redundant_unchanged_reads >= 3;
        if abab || failing_cmd_repeat || redundant_reads_stall {
            self.recovery_attempts += 1;
            if self.recovery_attempts > max_recoveries {
                let label = if abab {
                    let a = &self.recent[len - 2].name;
                    let b = &self.recent[len - 1].name;
                    format!("{a} <-> {b}")
                } else if redundant_reads_stall {
                    format!("{} {}", call.name, call_summary(&call.arguments))
                } else {
                    format!("run_command {}", call_summary(&call.arguments))
                };
                return ProgressOutcome::Halt(label.trim().to_string(), self.recovery_attempts);
            }
            let feedback = if abab {
                let a = &self.recent[len - 2];
                let b = &self.recent[len - 1];
                format!(
                    "Loop detected (recovery {}/{}): alternating calls ({} <-> {}) produced identical outputs without workspace changes. Change approach, edit code, or answer.",
                    self.recovery_attempts, max_recoveries, a.name, b.name
                )
            } else if redundant_reads_stall {
                format!(
                    "Loop detected (recovery {}/{}): repeated unchanged reads/searches without workspace edits. Use the collected context to edit code or answer.",
                    self.recovery_attempts, max_recoveries
                )
            } else {
                format!(
                    "Loop detected (recovery {}/{}): '{}' failed identically 3 times without intervening edits. Inspect the failure and change code or command.",
                    self.recovery_attempts,
                    max_recoveries,
                    call_summary(&call.arguments)
                )
            };
            self.recent.clear();
            self.redundant_unchanged_reads = 0;
            note = Some(feedback);
        }

        ProgressOutcome::Continue(note)
    }
}

fn observation_looks_failed(obs: &str) -> bool {
    let lower = obs.trim().to_ascii_lowercase();
    lower.starts_with("error")
        || lower.starts_with("failed")
        || lower.contains("exit code: some(")
        || lower.contains("command exited with code ")
}

fn canonical_tool_args(name: &str, raw: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return raw.trim().to_string();
    };
    if let Some(obj) = val.as_object_mut() {
        let keys: Vec<String> = obj.keys().cloned().collect();
        for k in keys {
            if obj.get(&k).is_some_and(serde_json::Value::is_null) {
                obj.remove(&k);
            }
        }
        if let Some(path) = obj
            .get("path")
            .and_then(|v| v.as_str())
            .map(normalize_rel_path)
        {
            if name == "grep" && (path.is_empty() || path == ".") {
                obj.remove("path");
            } else {
                obj.insert("path".into(), serde_json::Value::String(path));
            }
        }
        if name == "glob" {
            if let Some(pat) = obj
                .get("pattern")
                .and_then(|v| v.as_str())
                .map(normalize_rel_path)
            {
                obj.insert("pattern".into(), serde_json::Value::String(pat));
            }
        }
    }
    serde_json::to_string(&val).unwrap_or_else(|_| raw.trim().to_string())
}

fn normalize_rel_path(path: &str) -> String {
    let mut p = path.trim();
    while let Some(rest) = p.strip_prefix("./") {
        p = rest;
    }
    if p.len() > 1 {
        p = p.trim_end_matches('/');
    }
    p.to_string()
}
