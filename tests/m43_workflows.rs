use devcode::agent::{
    run_agent_with_config, ExitReason, LoopLimits, Model, Request, Response, ScriptedModel,
    ToolCall, Usage,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::discipline::compaction::estimate_tokens;
use devcode::profile::Profile;
use devcode::tools::{registry_with_context, MutationContext};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static CALL_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct RecordingModel {
    inner: ScriptedModel,
    requests: Arc<Mutex<Vec<Request>>>,
}
impl Model for RecordingModel {
    fn complete(&self, req: &Request) -> Result<Response, devcode::agent::ModelError> {
        self.requests.lock().unwrap().push(req.clone());
        self.inner.complete(req)
    }
    fn list_models(&self) -> Result<Vec<String>, devcode::agent::ModelError> {
        self.inner.list_models()
    }
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    let seq = CALL_SEQ.fetch_add(1, Ordering::Relaxed);
    ToolCall {
        id: format!("{name}_{seq}"),
        name: name.into(),
        thought_signature: None,
        arguments: args.to_string(),
    }
}

fn resp(calls: Vec<ToolCall>) -> Result<Response, devcode::agent::ModelError> {
    Ok(Response {
        text: Some("ok".into()),
        tool_calls: calls,
        usage: Usage::default(),
    })
}

fn tools(root: &Path) -> devcode::agent::ToolRegistry {
    registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "m43-workflows".into(),
        ApprovalPrompt::new(Cursor::new(vec![b'y'; 256]), Sink::default(), true, true),
    ))
}

fn seed_repo(root: &Path) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    for i in 0..20 {
        fs::write(
            root.join(format!("src/mod_{i:02}.rs")),
            format!(
                "// module {i}\npub fn fn_{i:02}(x: u64) -> u64 {{ x + {i} }}\n{}",
                "// context line for realistic size\n".repeat(35)
            ),
        )
        .unwrap();
    }
    fs::write(
        root.join("src/calc.rs"),
        "pub fn add_tax(n: u64) -> u64 { n + n / 5 }\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/calc_test.rs"),
        "#[test]\nfn ok() { assert_eq!(1, 1); }\n",
    )
    .unwrap();
}

/// Builds a differentiated script matching each H5f workflow category.
fn build_script(kind: &str, steps: usize) -> Vec<Result<Response, devcode::agent::ModelError>> {
    let mut s = Vec::with_capacity(steps + 2);
    match kind {
        "exploration" => {
            s.push(resp(vec![call("glob", json!({"pattern": "src/**/*.rs"}))]));
            s.push(resp(vec![call(
                "grep",
                json!({"pattern": "fn_", "mode": "symbol"}),
            )]));
            s.push(resp(vec![call(
                "grep",
                json!({"pattern": "add_tax", "mode": "deps"}),
            )]));
            for i in 3..steps {
                let idx = i % 20;
                s.push(resp(vec![call(
                    "read_file",
                    json!({"path": format!("src/mod_{idx:02}.rs")}),
                )]));
            }
        }
        "debugging" => {
            s.push(resp(vec![call(
                "declare_scope",
                json!({"files": ["src/calc.rs", "tests/calc_test.rs"], "reason": "debug tax"}),
            )]));
            s.push(resp(vec![call("run_command", json!({"command": "true"}))]));
            for i in 2..steps.saturating_sub(2) {
                if i % 5 == 0 {
                    s.push(resp(vec![call(
                        "write_file",
                        json!({
                            "path": "src/calc.rs",
                            "content": format!(
                                "pub fn add_tax(n: u64) -> u64 {{ n + n / {} }}\n",
                                10 + i
                            ),
                        }),
                    )]));
                } else if i % 5 == 1 {
                    s.push(resp(vec![call(
                        "write_file",
                        json!({
                            "path": "src/calc.rs",
                            "content": format!(
                                "pub fn add_tax(n: u64) -> u64 {{ n + n / {} }}\n",
                                20 + i
                            ),
                        }),
                    )]));
                } else {
                    s.push(resp(vec![call(
                        "read_file",
                        json!({"path": format!("src/mod_{:02}.rs", i % 20)}),
                    )]));
                }
            }
            s.push(resp(vec![
                call(
                    "write_file",
                    json!({"path": "src/calc.rs", "content": "pub fn add_tax(n: u64) -> u64 { n + n / 10 }\n"}),
                ),
                call(
                    "write_file",
                    json!({"path": "tests/calc_test.rs", "content": "#[test]\nfn ok() { assert_eq!(1, 1); }\n// debug workflow\n"}),
                ),
            ]));
            s.push(resp(vec![call("run_command", json!({"command": "true"}))]));
        }
        "refactoring" => {
            s.push(resp(vec![call(
                "grep",
                json!({"pattern": "fn_", "mode": "deps"}),
            )]));
            s.push(resp(vec![call(
                "read_file",
                json!({"path": "src/calc.rs"}),
            )]));
            for i in 2..steps.saturating_sub(1) {
                let idx = i % 20;
                let start_line = 1 + (i / 20) * 5;
                s.push(resp(vec![call(
                    "read_file",
                    json!({"path": format!("src/mod_{idx:02}.rs"), "start_line": start_line, "end_line": start_line + 30}),
                )]));
            }
            s.push(resp(vec![call("run_command", json!({"command": "true"}))]));
        }
        "test_recovery" => {
            s.push(resp(vec![call(
                "read_file",
                json!({"path": "src/calc.rs"}),
            )]));
            for i in 1..steps.saturating_sub(1) {
                if i % 4 == 1 {
                    s.push(resp(vec![call("run_command", json!({"command": "false"}))]));
                } else {
                    let start_line = 1 + (i / 20) * 5;
                    s.push(resp(vec![call(
                        "read_file",
                        json!({"path": format!("src/mod_{:02}.rs", i % 20), "start_line": start_line, "end_line": start_line + 30}),
                    )]));
                }
            }
            s.push(resp(vec![call("run_command", json!({"command": "true"}))]));
        }
        _ => {
            // extended_100: mixed glob, grep, reads, commands, evolving constraint
            s.push(resp(vec![call("glob", json!({"pattern": "src/**/*.rs"}))]));
            s.push(resp(vec![call(
                "grep",
                json!({"pattern": "fn_", "mode": "text"}),
            )]));
            for i in 2..steps {
                if i % 10 == 0 {
                    s.push(resp(vec![call("run_command", json!({"command": "true"}))]));
                } else if i % 7 == 0 {
                    s.push(resp(vec![call(
                        "grep",
                        json!({"pattern": &format!("fn_{:02}", i % 20), "mode": "symbol"}),
                    )]));
                } else {
                    let start_line = 1 + (i / 20) * 5;
                    s.push(resp(vec![call(
                        "read_file",
                        json!({"path": format!("src/mod_{:02}.rs", i % 20), "start_line": start_line, "end_line": start_line + 30}),
                    )]));
                }
            }
        }
    }
    s.push(resp(vec![]));
    s
}

/// Offline strategy replay on exact captured request history (0 production changes).
fn score_strategy(
    reqs: &[Request],
    full_unaged: &[devcode::agent::Message],
    batch: Option<usize>, // None = unaged, Some(1) = sliding_2, Some(4) = batch_4, Some(8) = batch_8
) -> serde_json::Value {
    const RECENT_KEEP: usize = 2;
    const AGE_MIN: usize = 600;
    let mut cumulative = 0u64;
    let mut cacheable = 0u64;
    let mut uncached = 0u64;
    let mut invalidations = 0usize;
    let mut prev: Vec<String> = Vec::new();
    let mut longest_unchanged = 0usize;

    for req in reqs {
        let sys_t = estimate_tokens(&req.system_prompt);
        let sch_t = estimate_tokens(&serde_json::to_string(&req.tools).unwrap_or_default());
        let len = req.messages.len().min(full_unaged.len());
        let mut msgs: Vec<String> = full_unaged[..len]
            .iter()
            .map(|m| m.content.clone())
            .collect();

        if let Some(bsize) = batch {
            let tool_pos: Vec<usize> = full_unaged[..len]
                .iter()
                .enumerate()
                .filter_map(|(i, m)| (m.role == devcode::agent::Role::Tool).then_some(i))
                .collect();
            if tool_pos.len() > RECENT_KEEP {
                let eligible = tool_pos.len() - RECENT_KEEP;
                let age_count = (eligible / bsize) * bsize;
                for &idx in tool_pos.iter().take(age_count) {
                    if msgs[idx].len() >= AGE_MIN {
                        let d = format!("{:x}", Sha256::digest(msgs[idx].as_bytes()));
                        msgs[idx] = format!("[aged sha256={} bytes={}]", &d[..8], msgs[idx].len());
                    }
                }
            }
        }

        let msg_t: u64 = msgs.iter().map(|s| estimate_tokens(s)).sum();
        let total = sys_t + sch_t + msg_t;
        cumulative += total;

        let shared = prev.len().min(msgs.len());
        let first_diff = (0..shared).find(|&i| prev[i] != msgs[i]);
        let prefix_len = first_diff.unwrap_or(shared);
        longest_unchanged = longest_unchanged.max(prefix_len);
        let hit = if prev.is_empty() {
            0
        } else {
            let pref_msg_t: u64 = msgs[..prefix_len].iter().map(|s| estimate_tokens(s)).sum();
            if first_diff.is_some() {
                invalidations += 1;
            }
            sys_t + sch_t + pref_msg_t
        };
        cacheable += hit;
        uncached += total.saturating_sub(hit);
        prev = msgs;
    }
    let cost = |d: f64| (uncached as f64 + cacheable as f64 * (1.0 - d)).round() as u64;
    json!({
        "cumulative_tokens": cumulative,
        "invalidations": invalidations,
        "longest_unchanged_prefix_msgs": longest_unchanged,
        "cost_0": cost(0.0),
        "cost_50": cost(0.50),
        "cost_75": cost(0.75),
        "cost_90": cost(0.90),
    })
}

#[test]
fn h5f_differentiated_workflows_across_windows() {
    let workflows = [
        ("exploration", 20usize),
        ("debugging", 30),
        ("refactoring", 40),
        ("test_recovery", 25),
        ("extended_100", 100),
    ];
    let windows = [4_096u64, 32_768, 128_000];
    let mut rows = Vec::new();

    for (kind, steps) in workflows {
        for w in windows {
            let dir = tempfile::tempdir().unwrap();
            seed_repo(dir.path());
            let mut config = Config::default();
            config.verification.test_command = Some("true".into());
            let recorded = Arc::new(Mutex::new(Vec::new()));
            let model = RecordingModel {
                inner: ScriptedModel::new(build_script(kind, steps)),
                requests: Arc::clone(&recorded),
            };
            let res = run_agent_with_config(
                Profile::Build,
                &model,
                &tools(dir.path()),
                "H5f realistic differentiated workflow",
                &LoopLimits {
                    max_steps: steps + 5,
                    context_window: Some(w),
                    ..LoopLimits::default()
                },
                dir.path(),
                &config,
            )
            .unwrap_or_else(|e| panic!("{kind} @ {w}: {e:?}"));
            assert_eq!(res.exit_reason, ExitReason::Completed, "{kind} @ {w}");
            let reqs = recorded.lock().unwrap();
            let full = res.full_messages.as_ref().unwrap_or(&res.messages);
            // Measure actual runtime invalidations on real Request.messages (with sliding_2 + FIFO fix!).
            let mut actual_inv = 0usize;
            let mut prev: Vec<&str> = Vec::new();
            for req in reqs.iter() {
                let shared = prev.len().min(req.messages.len());
                if (0..shared).any(|i| prev[i] != req.messages[i].content.as_str()) {
                    actual_inv += 1;
                }
                prev = req.messages.iter().map(|m| m.content.as_str()).collect();
            }
            rows.push(json!({
                "workflow": kind,
                "steps": steps,
                "window": w,
                "requests": reqs.len(),
                "compactions": res.compactions,
                "actual_runtime_invalidations": actual_inv,
                "unaged": score_strategy(&reqs, full, None),
                "sliding_2": score_strategy(&reqs, full, Some(1)),
                "batch_4": score_strategy(&reqs, full, Some(4)),
                "batch_8": score_strategy(&reqs, full, Some(8)),
            }));
        }
    }
    eprintln!("{}", json!({"suite": "H5f-workflows", "results": rows}));
    assert_eq!(rows.len(), 15);
}
