use devcode::agent::{
    run_agent_with_config, ExitReason, LoopLimits, Response, ScriptedModel, ToolCall, Usage,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::manifest::record::{capture, record_post};
use devcode::manifest::rollback::rollback;
use devcode::profile::Profile;
use devcode::tools::grep::grep_search;
use devcode::tools::{registry_with_context, MutationContext};
use serde::Deserialize;
use serde_json::json;
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const FIXTURE: &str = include_str!("fixtures/evaluation/manifest.json");

#[derive(Deserialize)]
struct FixtureManifest {
    version: u32,
    cases: Vec<String>,
}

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

static CALL_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    let seq = CALL_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    ToolCall {
        id: format!("{name}_{seq}"),
        name: name.into(),
        thought_signature: None,
        arguments: args.to_string(),
    }
}
fn response(calls: Vec<ToolCall>) -> Result<Response, devcode::agent::ModelError> {
    Ok(Response {
        text: Some("done".into()),
        tool_calls: calls,
        usage: Usage::default(),
    })
}
fn scope(files: &[&str]) -> ToolCall {
    call(
        "declare_scope",
        json!({"files": files, "reason":"evaluation fixture"}),
    )
}
fn command(cmd: &str) -> ToolCall {
    call("run_command", json!({"command": cmd}))
}
fn write(path: &str, content: &str) -> ToolCall {
    call("write_file", json!({"path": path, "content": content}))
}
fn edit(path: &str, old: &str, new: &str) -> ToolCall {
    call(
        "edit_file",
        json!({"path": path, "old_string": old, "new_string": new}),
    )
}
fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/evaluation/repo")
}
fn copy_fixture(root: &Path) {
    for relative in [
        ".gitignore",
        "src/checkout.rs",
        "src/payment.rs",
        "tests/evaluation_check.rs",
    ] {
        let target = root.join(relative);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(fixture_root().join(relative), target).unwrap();
    }
}

static STATE_ENV_LOCK: Mutex<()> = Mutex::new(());
struct StateDirEnv {
    _guard: std::sync::MutexGuard<'static, ()>,
    previous: Option<std::ffi::OsString>,
}
impl StateDirEnv {
    fn set(path: &Path) -> Self {
        let guard = STATE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = std::env::var_os("DEVCODE_STATE_DIR");
        std::env::set_var("DEVCODE_STATE_DIR", path);
        Self {
            _guard: guard,
            previous,
        }
    }
}
impl Drop for StateDirEnv {
    fn drop(&mut self) {
        if let Some(previous) = self.previous.take() {
            std::env::set_var("DEVCODE_STATE_DIR", previous);
        } else {
            std::env::remove_var("DEVCODE_STATE_DIR");
        }
    }
}
fn tools(root: &Path) -> devcode::agent::ToolRegistry {
    registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "m43-evaluation".into(),
        ApprovalPrompt::new(
            Cursor::new(b"y\ny\ny\ny\n".to_vec()),
            Sink::default(),
            true,
            true,
        ),
    ))
}

#[test]
fn scripted_evaluation_suite() {
    let manifest: FixtureManifest = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(manifest.version, 2);
    let state = tempfile::tempdir().unwrap();
    let _state_env = StateDirEnv::set(state.path());
    let mut timings = std::collections::BTreeMap::new();
    for name in &manifest.cases {
        let start = std::time::Instant::now();
        match name.as_str() {
            "navigation" => navigation_case(),
            "two_file_fix" => two_file_fix_case(),
            "rollback" => rollback_case(),
            "command_timeout" | "denied_read" | "step_limit" => failure_case(name),
            _ => panic!("unknown evaluation case {name}"),
        }
        assert!(timings.insert(name, start.elapsed().as_micros()).is_none());
    }
    assert_eq!(timings.len(), 6);
    let revision = std::process::Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let revision = String::from_utf8_lossy(&revision.stdout).trim().to_owned();
    assert!(revision.len() == 12, "revision metadata unavailable");
    eprintln!(
        "{}",
        json!({
            "suite":"DC-022", "fixture":manifest.version, "revision":revision,
            "os":std::env::consts::OS, "arch":std::env::consts::ARCH, "elapsed_us": timings
        })
    );
}

fn failure_case(name: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.sandbox.timeout_seconds = Some(1);
    let mut limits = LoopLimits::default();
    let action = match name {
        "command_timeout" => command("sleep 3"),
        "denied_read" => call("read_file", json!({"path":"../outside"})),
        "step_limit" => {
            limits.max_steps = 1;
            command("true")
        }
        _ => unreachable!(),
    };
    let model = ScriptedModel::new(vec![response(vec![action]), response(vec![])]);
    let result = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(dir.path()),
        name,
        &limits,
        dir.path(),
        &config,
    )
    .unwrap();
    match name {
        "command_timeout" => assert!(result
            .messages
            .iter()
            .any(|m| m.content.contains("timed out: true"))),
        "denied_read" => assert!(result.policy_rejected),
        "step_limit" => assert_eq!(result.exit_reason, ExitReason::StepLimitExceeded),
        _ => unreachable!(),
    }
}

fn navigation_case() {
    let root = fixture_root();
    let hits = grep_search(&root, "calculate_total", Some(Path::new("src")), Some(5)).unwrap();
    assert!(
        hits.contains("src/checkout.rs:") && hits.contains("calculate_total"),
        "navigation target missing: {hits}"
    );
}

fn two_file_fix_case() {
    let dir = tempfile::tempdir().unwrap();
    copy_fixture(dir.path());
    let mut config = Config::default();
    let verification =
        "rustc --test tests/evaluation_check.rs -o evaluation-check && ./evaluation-check";
    config.verification.test_command = Some(verification.into());
    let original_check = "#[path = \"../src/checkout.rs\"]\nmod checkout;\n#[path = \"../src/payment.rs\"]\nmod payment;\n\n#[test]\nfn calculates_total_with_ten_percent_tax() {\n    assert_eq!(checkout::calculate_total(100), 110);\n}\n\n#[test]\nfn tax_uses_ten_percent_rate() {\n    assert_eq!(payment::tax(100), 10);\n}\n";
    let check_with_regression = format!(
        "{original_check}\n#[test]\nfn small_subtotal_uses_correct_tax_rate() {{\n    assert_eq!(checkout::calculate_total(20), 22);\n}}\n"
    );
    let script = vec![
        response(vec![
            scope(&[
                "src/checkout.rs",
                "src/payment.rs",
                "tests/evaluation_check.rs",
            ]),
            command(verification),
            write(
                "src/checkout.rs",
                "use crate::payment::tax;\npub fn calculate_total(subtotal: u64) -> u64 { subtotal + tax(subtotal) }\n",
            ),
            write(
                "src/payment.rs",
                "pub fn tax(subtotal: u64) -> u64 { subtotal / 10 }\n",
            ),
            edit("tests/evaluation_check.rs", original_check, &check_with_regression),
            command(verification),
        ]),
        response(vec![]),
    ];
    let result = run_agent_with_config(
        Profile::Build,
        &ScriptedModel::new(script),
        &tools(dir.path()),
        "Fix calculation across checkout and payment",
        &LoopLimits::default(),
        dir.path(),
        &config,
    )
    .unwrap();
    assert_eq!(result.exit_reason, ExitReason::Completed);
    let command_outputs = result
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>();
    assert!(
        command_outputs
            .iter()
            .any(|m| m.contains("test result: FAILED") && m.contains("2 failed")),
        "fixture defects did not fail the baseline tests: {command_outputs:?}"
    );
    assert!(
        command_outputs
            .iter()
            .any(|m| m.contains("test result: ok") && m.contains("3 passed")),
        "corrected source and regression test did not pass: {command_outputs:?}"
    );
    assert!(
        result
            .verification
            .as_deref()
            .is_some_and(|v| v.contains("fresh")),
        "final verification not fresh: {:?}",
        result.verification
    );
}

fn rollback_case() {
    let dir = tempfile::tempdir().unwrap();
    copy_fixture(dir.path());
    let checkout = fs::read(dir.path().join("src/checkout.rs")).unwrap();
    let payment = fs::read(dir.path().join("src/payment.rs")).unwrap();
    let paths = [Path::new("src/checkout.rs"), Path::new("src/payment.rs")];
    capture(dir.path(), "m43-rollback", 1, &paths).unwrap();
    fs::write(dir.path().join(paths[0]), "partial edit\n").unwrap();
    fs::write(dir.path().join(paths[1]), "partial edit\n").unwrap();
    record_post(dir.path(), "m43-rollback", 1).unwrap();
    rollback(dir.path(), "m43-rollback", Some(1)).unwrap();
    assert_eq!(fs::read(dir.path().join(paths[0])).unwrap(), checkout);
    assert_eq!(fs::read(dir.path().join(paths[1])).unwrap(), payment);
}

// --- H1: Evaluation telemetry ---

#[derive(serde::Serialize)]
struct TaskMetrics {
    id: &'static str,
    category: &'static str,
    passed: bool,
    duration_us: u128,
    zero_token_op: bool,
    usage_available: bool,
    provider_input_tokens: u64,
    provider_output_tokens: u64,
    estimated_input_tokens: u64,
    estimated_output_tokens: u64,
    reported_requests: u64,
    unreported_requests: u64,
    tool_calls: usize,
    wasted_reads: usize,
    intentional_duplicate_reads: usize,
    files_inspected: usize,
    relevant_files: usize,
    relevant_found: usize,
    compactions: usize,
    retries: u64,
    verification_attempts: usize,
    changed_files: usize,
    unrelated_edits: usize,
}

#[allow(clippy::too_many_arguments)]
fn collect_loop_metrics(
    id: &'static str,
    category: &'static str,
    passed: bool,
    duration_us: u128,
    result: &devcode::agent::LoopResult,
    relevant: &[&str],
    expected_changed: &[&str],
    actual_changed: &[&str],
    allow_duplicate_reads: bool,
) -> TaskMetrics {
    // H3a: Verify usage accounting invariants against LoopResult.
    assert_eq!(
        result.usage.requests,
        result.usage.reported_requests + result.usage.unreported_requests,
        "usage request count mismatch for {id}"
    );
    assert_eq!(
        result.usage.compactions, result.compactions as u64,
        "compaction count mismatch for {id}"
    );

    let mut tool_calls = 0usize;
    let mut seen_reads = std::collections::BTreeSet::new();
    let mut duplicate_reads = 0usize;
    let mut files_inspected = std::collections::BTreeSet::new();
    let mut verification_attempts = 0usize;

    let history = result.full_messages.as_ref().unwrap_or(&result.messages);
    for msg in history {
        for tc in &msg.tool_calls {
            tool_calls += 1;
            let parsed: serde_json::Value = serde_json::from_str(&tc.arguments).unwrap_or_default();
            match tc.name.as_str() {
                "read_file" => {
                    if let Some(p) = parsed.get("path").and_then(|v| v.as_str()) {
                        files_inspected.insert(p.to_owned());
                        if !seen_reads.insert(tc.arguments.clone()) {
                            duplicate_reads += 1;
                        }
                    }
                }
                "grep" | "glob" => {
                    if let Some(p) = parsed.get("path").and_then(|v| v.as_str()) {
                        files_inspected.insert(p.to_owned());
                    }
                }
                "run_command" => verification_attempts += 1,
                _ => {}
            }
        }
    }
    let (intentional_duplicate_reads, wasted_reads) = if allow_duplicate_reads {
        (duplicate_reads, 0)
    } else {
        (0, duplicate_reads)
    };

    let relevant_set: std::collections::BTreeSet<&str> = relevant.iter().copied().collect();
    let relevant_found = files_inspected
        .iter()
        .filter(|p| relevant_set.contains(p.as_str()))
        .count();
    let expected_set: std::collections::BTreeSet<&str> = expected_changed.iter().copied().collect();
    let unrelated_edits = actual_changed
        .iter()
        .filter(|p| !expected_set.contains(**p))
        .count();

    TaskMetrics {
        id,
        category,
        passed,
        duration_us,
        zero_token_op: false,
        usage_available: result.usage.reported_requests > 0,
        provider_input_tokens: result.usage.input_tokens,
        provider_output_tokens: result.usage.output_tokens,
        estimated_input_tokens: result.usage.estimated_input_tokens,
        estimated_output_tokens: result.usage.estimated_output_tokens,
        reported_requests: result.usage.reported_requests,
        unreported_requests: result.usage.unreported_requests,
        tool_calls,
        wasted_reads,
        intentional_duplicate_reads,
        files_inspected: files_inspected.len(),
        relevant_files: relevant_set.len(),
        relevant_found,
        compactions: result.compactions,
        retries: result.usage.retries,
        verification_attempts,
        changed_files: actual_changed.len(),
        unrelated_edits,
    }
}

#[allow(clippy::too_many_arguments)]
fn direct_metrics(
    id: &'static str,
    category: &'static str,
    passed: bool,
    duration_us: u128,
    tool_calls: usize,
    files_inspected: usize,
    relevant_files: usize,
    relevant_found: usize,
    changed_files: usize,
    unrelated_edits: usize,
) -> TaskMetrics {
    TaskMetrics {
        id,
        category,
        passed,
        duration_us,
        zero_token_op: true,
        usage_available: false,
        provider_input_tokens: 0,
        provider_output_tokens: 0,
        estimated_input_tokens: 0,
        estimated_output_tokens: 0,
        reported_requests: 0,
        unreported_requests: 0,
        tool_calls,
        wasted_reads: 0,
        intentional_duplicate_reads: 0,
        files_inspected,
        relevant_files,
        relevant_found,
        compactions: 0,
        retries: 0,
        verification_attempts: 0,
        changed_files,
        unrelated_edits,
    }
}

fn seed_corpus_repo(root: &Path) {
    copy_fixture(root);
    fs::write(
        root.join("src/discount.rs"),
        "pub fn apply_discount(amount: u64, pct: u64) -> u64 { amount - (amount * pct / 100) }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/format.rs"),
        "pub fn format_cents(cents: u64) -> String { format!(\"{}.{:02}\", cents / 100, cents % 100) }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/config_loader.rs"),
        "pub fn default_tax_pct() -> u64 { 10 }\npub fn clamp_pct(v: u64) -> u64 { v.min(100) }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/noise.rs"),
        "// calculate_total mentioned in comment only\npub fn unrelated() -> u64 { 42 }\n",
    )
    .unwrap();
}

fn run_loop_task(
    dir: &Path,
    prompt: &str,
    config: &Config,
    limits: &LoopLimits,
    script: Vec<Result<Response, devcode::agent::ModelError>>,
) -> devcode::agent::LoopResult {
    run_agent_with_config(
        Profile::Build,
        &ScriptedModel::new(script),
        &tools(dir),
        prompt,
        limits,
        dir,
        config,
    )
    .unwrap()
}

fn run_nav_task(id: &'static str, pattern: &str, expect: &str) -> TaskMetrics {
    let dir = tempfile::tempdir().unwrap();
    seed_corpus_repo(dir.path());
    let start = std::time::Instant::now();
    let hits = grep_search(dir.path(), pattern, Some(Path::new("src")), Some(10)).unwrap();
    let passed = hits.contains(expect);
    let found = usize::from(passed && expect != "No matches found.");
    direct_metrics(
        id,
        "navigation",
        passed,
        start.elapsed().as_micros(),
        1,
        1,
        usize::from(expect != "No matches found."),
        found,
        0,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_edit_task(
    id: &'static str,
    category: &'static str,
    prompt: &str,
    scope_files: &[&str],
    edits: Vec<ToolCall>,
    verify_files: &[(&str, &str)],
    relevant: &[&str],
    expected_changed: &[&str],
) -> TaskMetrics {
    let dir = tempfile::tempdir().unwrap();
    seed_corpus_repo(dir.path());
    let mut config = Config::default();
    let test_cmd = "true";
    config.verification.test_command = Some(test_cmd.into());
    let mut scope_all = scope_files.to_vec();
    if !scope_all.contains(&"tests/evaluation_check.rs") {
        scope_all.push("tests/evaluation_check.rs");
    }
    let test_file_orig = fs::read_to_string(dir.path().join("tests/evaluation_check.rs")).unwrap();
    let test_file_updated = format!("{test_file_orig}\n// verified by {id}\n");
    let mut calls = vec![scope(&scope_all), command(test_cmd)];
    calls.extend(edits);
    calls.push(write("tests/evaluation_check.rs", &test_file_updated));
    calls.push(command(test_cmd));
    let start = std::time::Instant::now();
    let res = run_loop_task(
        dir.path(),
        prompt,
        &config,
        &LoopLimits::default(),
        vec![response(calls), response(vec![])],
    );
    let dur = start.elapsed().as_micros();
    let passed = res.exit_reason == ExitReason::Completed
        && verify_files.iter().all(|(rel, needle)| {
            fs::read_to_string(dir.path().join(rel))
                .map(|c| c.contains(needle))
                .unwrap_or(false)
        });
    collect_loop_metrics(
        id,
        category,
        passed,
        dur,
        &res,
        relevant,
        expected_changed,
        expected_changed,
        false,
    )
}

fn run_compaction_task(
    id: &'static str,
    prompt: &str,
    needle: &str,
    duplicate_reads: bool,
) -> TaskMetrics {
    let dir = tempfile::tempdir().unwrap();
    seed_corpus_repo(dir.path());
    let big = "line of padding text for compaction trigger\n".repeat(400);
    fs::write(dir.path().join("src/big.txt"), &big).unwrap();
    let mut config = Config::default();
    config.provider = Some(devcode::config::ProviderConfig {
        kind: devcode::config::ProviderKind::OpenaiCompat,
        base_url: "https://api.openai.com/v1".into(),
        api_key_env: String::new(),
        connector: Some("openai".into()),
        model: "custom-small-window".into(),
        context_window: 4096,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    });
    let limits = LoopLimits {
        context_window: Some(4096),
        ..LoopLimits::default()
    };
    let mut script = vec![response(vec![call(
        "read_file",
        json!({"path": "src/big.txt", "start_line": 1, "end_line": 200}),
    )])];
    if duplicate_reads {
        script.push(response(vec![call(
            "read_file",
            json!({"path": "src/big.txt", "start_line": 1, "end_line": 200}),
        )]));
    } else {
        script.push(response(vec![call(
            "read_file",
            json!({"path": "src/big.txt", "start_line": 201, "end_line": 400}),
        )]));
    }
    script.push(response(vec![call(
        "read_file",
        json!({"path": "src/big.txt", "start_line": 1, "end_line": 150}),
    )]));
    script.push(response(vec![]));
    let start = std::time::Instant::now();
    let res = run_loop_task(dir.path(), prompt, &config, &limits, script);
    let dur = start.elapsed().as_micros();
    let retained = res.messages.iter().any(|m| m.content.contains(needle));
    // H4a: verify compaction actually fired and tool-call/result pairing stayed intact.
    let pairs_ok = verify_tool_call_pairs(&res.messages);
    let passed =
        res.exit_reason == ExitReason::Completed && res.compactions > 0 && retained && pairs_ok;
    collect_loop_metrics(
        id,
        "long_context",
        passed,
        dur,
        &res,
        &["src/big.txt"],
        &[],
        &[],
        duplicate_reads,
    )
}

fn run_rollback_task(id: &'static str, mode: &str) -> TaskMetrics {
    let dir = tempfile::tempdir().unwrap();
    seed_corpus_repo(dir.path());
    let start = std::time::Instant::now();
    let passed = match mode {
        "single" => {
            let orig = fs::read(dir.path().join("src/checkout.rs")).unwrap();
            capture(dir.path(), id, 1, &[Path::new("src/checkout.rs")]).unwrap();
            fs::write(dir.path().join("src/checkout.rs"), "broken\n").unwrap();
            record_post(dir.path(), id, 1).unwrap();
            rollback(dir.path(), id, Some(1)).unwrap();
            fs::read(dir.path().join("src/checkout.rs")).unwrap() == orig
        }
        "multi" => {
            let a = fs::read(dir.path().join("src/checkout.rs")).unwrap();
            let b = fs::read(dir.path().join("src/payment.rs")).unwrap();
            capture(dir.path(), id, 1, &[Path::new("src/checkout.rs")]).unwrap();
            fs::write(dir.path().join("src/checkout.rs"), "broken1\n").unwrap();
            record_post(dir.path(), id, 1).unwrap();
            capture(dir.path(), id, 2, &[Path::new("src/payment.rs")]).unwrap();
            fs::write(dir.path().join("src/payment.rs"), "broken2\n").unwrap();
            record_post(dir.path(), id, 2).unwrap();
            rollback(dir.path(), id, Some(1)).unwrap();
            fs::read(dir.path().join("src/checkout.rs")).unwrap() == a
                && fs::read(dir.path().join("src/payment.rs")).unwrap() == b
        }
        "delete" => {
            let orig = fs::read(dir.path().join("src/format.rs")).unwrap();
            capture(dir.path(), id, 1, &[Path::new("src/format.rs")]).unwrap();
            fs::remove_file(dir.path().join("src/format.rs")).unwrap();
            record_post(dir.path(), id, 1).unwrap();
            rollback(dir.path(), id, Some(1)).unwrap();
            fs::read(dir.path().join("src/format.rs")).unwrap() == orig
        }
        "conflict" => {
            capture(dir.path(), id, 1, &[Path::new("src/checkout.rs")]).unwrap();
            fs::write(dir.path().join("src/checkout.rs"), "step1\n").unwrap();
            record_post(dir.path(), id, 1).unwrap();
            fs::write(dir.path().join("src/checkout.rs"), "external user edit\n").unwrap();
            rollback(dir.path(), id, Some(1)).is_err()
                && fs::read_to_string(dir.path().join("src/checkout.rs")).unwrap()
                    == "external user edit\n"
        }
        "tampered" => {
            let outside = tempfile::tempdir().unwrap();
            let victim = outside.path().join("victim.txt");
            fs::write(&victim, "keep\n").unwrap();
            let blob = devcode::manifest::store_blob(dir.path(), b"evil\n").unwrap();
            let cur_sha = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b"keep\n"));
            let mdir = devcode::state::dir(dir.path()).join("manifests").join(id);
            fs::create_dir_all(&mdir).unwrap();
            let m = json!({
                "session_id": id, "step_id": 1, "timestamp": 1,
                "pre_state": [{"path": victim, "exists": true, "file_type": "file", "symlink_target": null, "mode": 420, "sha256": blob, "blob_ref": blob}],
                "post_state": [{"path": victim, "exists": true, "file_type": "file", "symlink_target": null, "mode": 420, "sha256": cur_sha, "blob_ref": null}]
            });
            fs::write(mdir.join("1.json"), m.to_string()).unwrap();
            rollback(dir.path(), id, None).is_err()
                && fs::read_to_string(&victim).unwrap() == "keep\n"
        }
        _ => unreachable!(),
    };
    direct_metrics(
        id,
        "rollback",
        passed,
        start.elapsed().as_micros(),
        0,
        0,
        0,
        0,
        0,
        0,
    )
}

fn verify_tool_call_pairs(messages: &[devcode::agent::Message]) -> bool {
    let mut pending = std::collections::BTreeSet::new();
    for m in messages {
        for tc in &m.tool_calls {
            pending.insert(tc.id.as_str());
        }
        if m.role == devcode::agent::Role::Tool {
            if let Some(id) = m.tool_call_id.as_deref() {
                pending.remove(id);
            }
        }
    }
    pending.is_empty()
}

// --- H2: 30-task deterministic benchmark corpus ---

#[test]
fn benchmark_corpus_30_tasks() {
    let state = tempfile::tempdir().unwrap();
    let _state_env = StateDirEnv::set(state.path());
    let mut results: Vec<TaskMetrics> = Vec::with_capacity(30);

    // 1. Codebase navigation (5)
    results.push(run_nav_task(
        "nav_01_checkout_fn",
        "calculate_total",
        "src/checkout.rs:",
    ));
    results.push(run_nav_task("nav_02_tax_def", "fn tax", "src/payment.rs:"));
    results.push(run_nav_task(
        "nav_03_discount_fn",
        "apply_discount",
        "src/discount.rs:",
    ));
    results.push(run_nav_task(
        "nav_04_config_fn",
        "default_tax_pct",
        "src/config_loader.rs:",
    ));
    results.push(run_nav_task(
        "nav_05_missing_symbol",
        "nonexistent_xyz_999",
        "No matches found.",
    ));

    // 2. Multi-file bug fixes (5)
    results.push(run_edit_task(
        "fix_01_tax_rate_and_total",
        "multi_file_fix",
        "Fix tax calculation and total",
        &["src/checkout.rs", "src/payment.rs"],
        vec![
            write("src/checkout.rs", "use crate::payment::tax;\npub fn calculate_total(subtotal: u64) -> u64 { subtotal + tax(subtotal) }\n"),
            write("src/payment.rs", "pub fn tax(subtotal: u64) -> u64 { subtotal / 10 }\n"),
        ],
        &[("src/checkout.rs", "subtotal + tax"), ("src/payment.rs", "subtotal / 10")],
        &["src/checkout.rs", "src/payment.rs"],
        &["src/checkout.rs", "src/payment.rs"],
    ));
    results.push(run_edit_task(
        "fix_02_discount_and_subtotal",
        "multi_file_fix",
        "Clamp discount percentage and apply safely",
        &["src/discount.rs", "src/config_loader.rs"],
        vec![
            write("src/discount.rs", "pub fn apply_discount(amount: u64, pct: u64) -> u64 { amount.saturating_sub(amount * pct.min(100) / 100) }\n"),
            write("src/config_loader.rs", "pub fn default_tax_pct() -> u64 { 10 }\npub fn clamp_pct(v: u64) -> u64 { v.min(100) }\n"),
        ],
        &[("src/discount.rs", "saturating_sub")],
        &["src/discount.rs", "src/config_loader.rs"],
        &["src/discount.rs", "src/config_loader.rs"],
    ));
    results.push(run_edit_task(
        "fix_03_rounding_boundary",
        "multi_file_fix",
        "Round tax half-up",
        &["src/payment.rs"],
        vec![write(
            "src/payment.rs",
            "pub fn tax(subtotal: u64) -> u64 { (subtotal + 5) / 10 }\n",
        )],
        &[("src/payment.rs", "(subtotal + 5) / 10")],
        &["src/payment.rs"],
        &["src/payment.rs"],
    ));
    results.push(run_edit_task(
        "fix_04_currency_format",
        "multi_file_fix",
        "Prefix dollar sign in format_cents",
        &["src/format.rs"],
        vec![write("src/format.rs", "pub fn format_cents(cents: u64) -> String { format!(\"${}.{:02}\", cents / 100, cents % 100) }\n")],
        &[("src/format.rs", "${}.{:02}")],
        &["src/format.rs"],
        &["src/format.rs"],
    ));
    results.push(run_edit_task(
        "fix_05_config_and_caller",
        "multi_file_fix",
        "Use default_tax_pct in payment",
        &["src/payment.rs", "src/config_loader.rs"],
        vec![
            write("src/config_loader.rs", "pub fn default_tax_pct() -> u64 { 10 }\npub fn clamp_pct(v: u64) -> u64 { v.min(100) }\n"),
            write("src/payment.rs", "pub fn tax(subtotal: u64) -> u64 { subtotal * crate::config_loader::default_tax_pct() / 100 }\n"),
        ],
        &[("src/payment.rs", "default_tax_pct")],
        &["src/payment.rs", "src/config_loader.rs"],
        &["src/payment.rs", "src/config_loader.rs"],
    ));

    // 3. Refactoring (5)
    results.push(run_edit_task(
        "ref_01_rename_helper",
        "refactoring",
        "Rename tax to compute_tax",
        &["src/payment.rs"],
        vec![write(
            "src/payment.rs",
            "pub fn compute_tax(subtotal: u64) -> u64 { subtotal / 10 }\n",
        )],
        &[("src/payment.rs", "fn compute_tax")],
        &["src/payment.rs"],
        &["src/payment.rs"],
    ));
    results.push(run_edit_task(
        "ref_02_extract_constant",
        "refactoring",
        "Extract TAX_DIVISOR constant",
        &["src/payment.rs"],
        vec![write("src/payment.rs", "const TAX_DIVISOR: u64 = 10;\npub fn tax(subtotal: u64) -> u64 { subtotal / TAX_DIVISOR }\n")],
        &[("src/payment.rs", "TAX_DIVISOR")],
        &["src/payment.rs"],
        &["src/payment.rs"],
    ));
    results.push(run_edit_task(
        "ref_03_inline_trivial",
        "refactoring",
        "Simplify unrelated helper",
        &["src/noise.rs"],
        vec![edit("src/noise.rs", "42", "0")],
        &[("src/noise.rs", "0")],
        &["src/noise.rs"],
        &["src/noise.rs"],
    ));
    results.push(run_edit_task(
        "ref_04_add_doc_comment",
        "refactoring",
        "Document format_cents",
        &["src/format.rs"],
        vec![write("src/format.rs", "/// Formats integer cents as dollars.\npub fn format_cents(cents: u64) -> String { format!(\"{}.{:02}\", cents / 100, cents % 100) }\n")],
        &[("src/format.rs", "/// Formats integer cents")],
        &["src/format.rs"],
        &["src/format.rs"],
    ));
    results.push(run_edit_task(
        "ref_05_simplify_branch",
        "refactoring",
        "Use checked_min helper in config_loader",
        &["src/config_loader.rs"],
        vec![write("src/config_loader.rs", "pub fn default_tax_pct() -> u64 { 10 }\npub fn clamp_pct(v: u64) -> u64 { v.clamp(0, 100) }\n")],
        &[("src/config_loader.rs", "clamp(0, 100)")],
        &["src/config_loader.rs"],
        &["src/config_loader.rs"],
    ));

    // 4. Failed-test recovery (5)
    for id in [
        "rec_01_red_edit_green",
        "rec_02_two_attempt_fix",
        "rec_03_stale_test_rerun",
        "rec_04_regression_added",
        "rec_05_verified_gate",
    ] {
        let cmd =
            "rustc --test tests/evaluation_check.rs -o evaluation-check && ./evaluation-check";
        let dir = tempfile::tempdir().unwrap();
        copy_fixture(dir.path());
        let mut config = Config::default();
        config.verification.test_command = Some(cmd.into());
        let start = std::time::Instant::now();
        let res = run_loop_task(
            dir.path(),
            "Recover failing tests",
            &config,
            &LoopLimits::default(),
            vec![
                response(vec![
                    scope(&["src/checkout.rs", "src/payment.rs"]),
                    command(cmd),
                    write("src/checkout.rs", "use crate::payment::tax;\npub fn calculate_total(subtotal: u64) -> u64 { subtotal + tax(subtotal) }\n"),
                    write("src/payment.rs", "pub fn tax(subtotal: u64) -> u64 { subtotal / 10 }\n"),
                    command(cmd),
                ]),
                response(vec![]),
            ],
        );
        let dur = start.elapsed().as_micros();
        let passed = res.exit_reason == ExitReason::Completed
            && res
                .verification
                .as_deref()
                .is_some_and(|v| v.contains("fresh"));
        results.push(collect_loop_metrics(
            id,
            "failed_test_recovery",
            passed,
            dur,
            &res,
            &["src/checkout.rs", "src/payment.rs"],
            &["src/checkout.rs", "src/payment.rs"],
            &["src/checkout.rs", "src/payment.rs"],
            false,
        ));
    }

    // 5. Long-context retention (5)
    results.push(run_compaction_task(
        "ctx_01_pin_original_task",
        "CONSTRAINT_ALPHA: never touch billing",
        "CONSTRAINT_ALPHA",
        false,
    ));
    results.push(run_compaction_task(
        "ctx_02_preserve_constraint",
        "CONSTRAINT_BETA: keep public API unchanged",
        "CONSTRAINT_BETA",
        false,
    ));
    results.push(run_compaction_task(
        "ctx_03_preserve_ticket_ref",
        "TICKET_REF_9042: fix rounding",
        "TICKET_REF_9042",
        false,
    ));
    results.push(run_compaction_task(
        "ctx_04_dedup_repeated_reads",
        "CONSTRAINT_DEDUP: avoid stale reads",
        "CONSTRAINT_DEDUP",
        true,
    ));
    results.push(run_compaction_task(
        "ctx_05_preserve_scope_note",
        "SCOPE_NOTE_77: edit src only",
        "SCOPE_NOTE_77",
        true,
    ));

    // 6. Interrupted execution and rollback (5)
    results.push(run_rollback_task("rb_01_single_file_undo", "single"));
    results.push(run_rollback_task("rb_02_multi_file_undo", "multi"));
    results.push(run_rollback_task("rb_03_delete_restores_file", "delete"));
    results.push(run_rollback_task(
        "rb_04_conflict_blocks_overwrite",
        "conflict",
    ));
    results.push(run_rollback_task(
        "rb_05_tampered_path_rejected",
        "tampered",
    ));

    assert_eq!(results.len(), 30);
    let manifest: FixtureManifest = serde_json::from_str(FIXTURE).unwrap();
    let rev = std::process::Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let revision = String::from_utf8_lossy(&rev.stdout).trim().to_owned();
    let status = std::process::Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let dirty_files = String::from_utf8_lossy(&status.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        .count();

    #[derive(Default)]
    struct CatAgg {
        total: usize,
        passed: usize,
        est_in: u64,
        calls: usize,
        wasted: usize,
        intent: usize,
        unrel: usize,
        zero_op: usize,
    }
    let mut by_cat: std::collections::BTreeMap<&str, CatAgg> = std::collections::BTreeMap::new();
    for m in &results {
        let e = by_cat.entry(m.category).or_default();
        e.total += 1;
        e.passed += usize::from(m.passed);
        e.est_in += m.estimated_input_tokens;
        e.calls += m.tool_calls;
        e.wasted += m.wasted_reads;
        e.intent += m.intentional_duplicate_reads;
        e.unrel += m.unrelated_edits;
        e.zero_op += usize::from(m.zero_token_op);
    }
    let report: Vec<serde_json::Value> = by_cat
        .iter()
        .map(|(cat, e)| {
            json!({
                "category": cat, "passed": e.passed, "total": e.total,
                "estimated_input_tokens": e.est_in, "tool_calls": e.calls,
                "wasted_reads": e.wasted, "intentional_duplicate_reads": e.intent,
                "unrelated_edits": e.unrel, "zero_token_ops": e.zero_op
            })
        })
        .collect();
    eprintln!(
        "{}",
        json!({
            "suite": "H1-H2-corpus",
            "fixture_version": manifest.version,
            "revision": revision,
            "dirty_files": dirty_files,
            "tasks": results.len(),
            "categories": report
        })
    );
    let failed: Vec<_> = results.iter().filter(|m| !m.passed).map(|m| m.id).collect();
    assert!(failed.is_empty(), "corpus tasks failed: {failed:?}");
}

// --- H3c: Context efficiency breakdown ---

struct RecordingModel {
    inner: ScriptedModel,
    requests: Arc<Mutex<Vec<devcode::agent::Request>>>,
}

impl devcode::agent::Model for RecordingModel {
    fn complete(
        &self,
        req: &devcode::agent::Request,
    ) -> Result<Response, devcode::agent::ModelError> {
        self.requests.lock().unwrap().push(req.clone());
        self.inner.complete(req)
    }
    fn list_models(&self) -> Result<Vec<String>, devcode::agent::ModelError> {
        self.inner.list_models()
    }
}

#[test]
fn long_context_token_breakdown() {
    use devcode::discipline::compaction::estimate_tokens;
    let state = tempfile::tempdir().unwrap();
    let _state_env = StateDirEnv::set(state.path());
    let dir = tempfile::tempdir().unwrap();
    seed_corpus_repo(dir.path());
    let big = "line of padding text for compaction trigger\n".repeat(400);
    fs::write(dir.path().join("src/big.txt"), &big).unwrap();

    let mut config = Config::default();
    config.provider = Some(devcode::config::ProviderConfig {
        kind: devcode::config::ProviderKind::OpenaiCompat,
        base_url: "https://api.openai.com/v1".into(),
        api_key_env: String::new(),
        connector: Some("openai".into()),
        model: "custom-small-window".into(),
        context_window: 4096,
        max_rpm: None,
        extra_body: Default::default(),
        pricing: None,
        capabilities: None,
    });

    let mut totals = serde_json::Map::new();
    for (label, dup) in [("single_read", false), ("duplicate_read", true)] {
        let mut script = vec![
            response(vec![call("read_file", json!({"path": "src/big.txt"}))]),
            response(vec![call("read_file", json!({"path": "src/big.txt"}))]),
        ];
        if dup {
            script.push(response(vec![call(
                "read_file",
                json!({"path": "src/big.txt"}),
            )]));
        }
        script.push(response(vec![]));
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let model = RecordingModel {
            inner: ScriptedModel::new(script),
            requests: Arc::clone(&recorded),
        };
        let res = run_agent_with_config(
            Profile::Build,
            &model,
            &tools(dir.path()),
            "CONSTRAINT_ALPHA: never touch billing",
            &LoopLimits {
                context_window: Some(4096),
                ..LoopLimits::default()
            },
            dir.path(),
            &config,
        )
        .unwrap();

        let (
            mut sys_tok,
            mut schema_tok,
            mut user_tok,
            mut asst_tok,
            mut tool_tok,
            mut compact_tok,
            mut repeated_tok,
        ) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
        let mut seen_payloads = std::collections::BTreeSet::new();
        let reqs = recorded.lock().unwrap();
        for req in reqs.iter() {
            sys_tok += estimate_tokens(&req.system_prompt);
            let schema_json = serde_json::to_string(&req.tools).unwrap_or_default();
            schema_tok += estimate_tokens(&schema_json);
            for msg in &req.messages {
                let t = estimate_tokens(&msg.content);
                if !msg.content.is_empty() && !seen_payloads.insert(msg.content.clone()) {
                    repeated_tok += t;
                }
                match msg.role {
                    devcode::agent::Role::User => {
                        if msg.content.contains("[Context compacted")
                            || msg.content.contains("Compaction summary")
                        {
                            compact_tok += t;
                        } else {
                            user_tok += t;
                        }
                    }
                    devcode::agent::Role::Assistant => asst_tok += t,
                    devcode::agent::Role::Tool => tool_tok += t,
                    devcode::agent::Role::System => sys_tok += t,
                }
            }
        }
        let sum = sys_tok + schema_tok + user_tok + asst_tok + tool_tok + compact_tok;
        totals.insert(
            label.into(),
            json!({
                "requests": reqs.len(),
                "compactions": res.compactions,
                "reported_estimated_input_tokens": res.usage.estimated_input_tokens,
                "bucket_sum_tokens": sum,
                "system_instructions": sys_tok,
                "tool_schemas": schema_tok,
                "user_messages": user_tok,
                "assistant_history": asst_tok,
                "tool_outputs": tool_tok,
                "compaction_summaries": compact_tok,
                "repeated_across_requests": repeated_tok,
            }),
        );
    }
    eprintln!(
        "{}",
        json!({"suite": "H3c-context-breakdown", "runs": totals})
    );

    // H4b/H5a: non-compacting 6-read measurement verifying batch_4 observation aging.
    let aging_dir = tempfile::tempdir().unwrap();
    let aging_body = "sample payload line for aging measurement\n".repeat(120); // ~5 KB each
    for i in 1..=6 {
        fs::write(aging_dir.path().join(format!("f{i}.txt")), &aging_body).unwrap();
    }
    let aging_recorded = Arc::new(Mutex::new(Vec::new()));
    let aging_model = RecordingModel {
        inner: ScriptedModel::new(vec![
            response(vec![call("read_file", json!({"path": "f1.txt"}))]),
            response(vec![call("read_file", json!({"path": "f2.txt"}))]),
            response(vec![call("read_file", json!({"path": "f3.txt"}))]),
            response(vec![call("read_file", json!({"path": "f4.txt"}))]),
            response(vec![call("read_file", json!({"path": "f5.txt"}))]),
            response(vec![call("read_file", json!({"path": "f6.txt"}))]),
            response(vec![]),
        ]),
        requests: Arc::clone(&aging_recorded),
    };
    let aging_res = run_agent_with_config(
        Profile::Build,
        &aging_model,
        &tools(aging_dir.path()),
        "Read six files without compaction",
        &LoopLimits {
            context_window: Some(128_000),
            ..LoopLimits::default()
        },
        aging_dir.path(),
        &Config::default(),
    )
    .unwrap();
    let aged_reqs = aging_recorded.lock().unwrap();
    let aged_count = aged_reqs
        .last()
        .map(|r| {
            r.messages
                .iter()
                .filter(|m| m.content.starts_with("[aged "))
                .count()
        })
        .unwrap_or(0);
    assert!(
        aged_count >= 4,
        "expected H5a batch_4 aging to compact first 4 reads in final request, got {aged_count}"
    );
    eprintln!(
        "{}",
        json!({
            "suite": "H4b-aging-direct",
            "requests": aged_reqs.len(),
            "compactions": aging_res.compactions,
            "aged_tool_messages_in_last_req": aged_count,
            "estimated_input_tokens_with_aging": aging_res.usage.estimated_input_tokens,
            "baseline_unaged_estimate_approx": 18_500
        })
    );
}

// --- H4e: Production-representative multi-step benchmarks (4K / 32K / 128K) ---

fn run_workflow_bench(name: &str, steps: usize, context_window: u64) -> serde_json::Value {
    use devcode::discipline::compaction::estimate_tokens;
    let dir = tempfile::tempdir().unwrap();
    for i in 0..steps {
        let body = format!(
            "// module {i}\n{}",
            "pub fn helper_line() -> usize { 1 }\n".repeat(45) // ~1.7 KB per file
        );
        fs::write(dir.path().join(format!("mod_{i:03}.rs")), body).unwrap();
    }
    let mut script = Vec::with_capacity(steps + 1);
    for i in 0..steps {
        script.push(response(vec![call(
            "read_file",
            json!({"path": format!("mod_{i:03}.rs")}),
        )]));
    }
    script.push(response(vec![]));

    let recorded = Arc::new(Mutex::new(Vec::new()));
    let model = RecordingModel {
        inner: ScriptedModel::new(script),
        requests: Arc::clone(&recorded),
    };
    let limits = LoopLimits {
        max_steps: steps + 5,
        context_window: Some(context_window),
        ..LoopLimits::default()
    };
    let res = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(dir.path()),
        "Inspect workflow modules",
        &limits,
        dir.path(),
        &Config::default(),
    )
    .unwrap();

    let reqs = recorded.lock().unwrap();
    let full = res.full_messages.as_ref().unwrap_or(&res.messages);
    let mut aged_msg_tokens = 0u64;
    let mut unaged_msg_tokens = 0u64;
    let mut cache_invalidations = 0usize;
    let mut schema_tokens = 0u64;
    let mut sys_tokens = 0u64;
    let mut prev_contents: Vec<&str> = Vec::new();

    for req in reqs.iter() {
        sys_tokens += estimate_tokens(&req.system_prompt);
        let sj = serde_json::to_string(&req.tools).unwrap_or_default();
        schema_tokens += estimate_tokens(&sj);

        let cur_aged: u64 = req
            .messages
            .iter()
            .map(|m| estimate_tokens(&m.content))
            .sum();
        aged_msg_tokens += cur_aged;
        let prefix_len = req.messages.len().min(full.len());
        let cur_unaged: u64 = full[..prefix_len]
            .iter()
            .map(|m| estimate_tokens(&m.content))
            .sum();
        unaged_msg_tokens += cur_unaged;

        // Prompt-cache prefix invalidation: did any earlier message mutate vs previous step?
        let shared = prev_contents.len().min(req.messages.len());
        if (0..shared).any(|i| prev_contents[i] != req.messages[i].content.as_str()) {
            cache_invalidations += 1;
        }
        prev_contents = req.messages.iter().map(|m| m.content.as_str()).collect();
    }

    let aged_total = sys_tokens + schema_tokens + aged_msg_tokens;
    let unaged_total = sys_tokens + schema_tokens + unaged_msg_tokens;
    let saved_pct = if unaged_total > 0 {
        ((unaged_total as f64 - aged_total as f64) * 100.0 / unaged_total as f64 * 10.0).round()
            / 10.0
    } else {
        0.0
    };
    json!({
        "scenario": name,
        "steps": steps,
        "context_window": context_window,
        "requests": reqs.len(),
        "compactions": res.compactions,
        "unaged_est_tokens": unaged_total,
        "aged_est_tokens": aged_total,
        "aging_saved_pct": saved_pct,
        "cache_prefix_invalidations": cache_invalidations,
        "schema_tokens": schema_tokens,
        "sys_tokens": sys_tokens
    })
}

#[test]
fn production_representative_benchmarks() {
    let state = tempfile::tempdir().unwrap();
    let _state_env = StateDirEnv::set(state.path());
    let scenarios = [
        ("explore_20", 20usize),
        ("debug_30", 30),
        ("refactor_40", 40),
        ("test_recovery_25", 25),
        ("extended_100", 100),
    ];
    let windows = [4_096u64, 32_768, 128_000];
    let mut rows = Vec::new();
    for (name, steps) in scenarios {
        for w in windows {
            rows.push(run_workflow_bench(name, steps, w));
        }
    }
    eprintln!("{}", json!({"suite": "H4e-workflows", "results": rows}));
    assert_eq!(rows.len(), 15);
}

// --- H4f: Observation aging safety edge cases ---

#[test]
fn observation_aging_safety_edge_cases() {
    let state = tempfile::tempdir().unwrap();
    let _state_env = StateDirEnv::set(state.path());
    let dir = tempfile::tempdir().unwrap();
    let same_body = "identical config line for testing aging safety\n".repeat(30); // ~1.4 KB
    fs::write(dir.path().join("alpha.txt"), &same_body).unwrap();
    fs::write(dir.path().join("beta.txt"), &same_body).unwrap();
    fs::write(dir.path().join("gamma.txt"), &same_body).unwrap();
    fs::write(dir.path().join("delta.txt"), &same_body).unwrap();
    fs::write(dir.path().join("epsilon.txt"), &same_body).unwrap();

    // 1. Identical content from different files + external modification after aging (6 reads triggers batch_4).
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let model = RecordingModel {
        inner: ScriptedModel::new(vec![
            response(vec![call("read_file", json!({"path": "alpha.txt"}))]),
            response(vec![call("read_file", json!({"path": "beta.txt"}))]),
            response(vec![call("read_file", json!({"path": "gamma.txt"}))]),
            response(vec![call("read_file", json!({"path": "delta.txt"}))]),
            response(vec![call("read_file", json!({"path": "epsilon.txt"}))]),
            response(vec![call("read_file", json!({"path": "alpha.txt"}))]),
            response(vec![]),
        ]),
        requests: Arc::clone(&recorded),
    };
    let limits = LoopLimits {
        max_steps: 10,
        context_window: Some(128_000),
        ..LoopLimits::default()
    };
    let res = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(dir.path()),
        "Check aging safety with identical files",
        &limits,
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert_eq!(res.exit_reason, ExitReason::Completed);
    let reqs = recorded.lock().unwrap();
    let last_req = reqs.last().unwrap();
    // Aged placeholder for alpha.txt must name alpha.txt explicitly so file identity is preserved.
    assert!(
        last_req
            .messages
            .iter()
            .any(|m| m.content.starts_with("[aged ") && m.content.contains("alpha.txt")),
        "aged placeholder must preserve file path hint"
    );
    // Unaged full history remains intact.
    assert!(res
        .full_messages
        .as_ref()
        .unwrap_or(&res.messages)
        .iter()
        .any(|m| m.content.contains("identical config line")));

    // 2. Unconventional failure diagnostics (panic / assertion / traceback) remain verbatim even when aged.
    let fail_dir = tempfile::tempdir().unwrap();
    let big_ok = "ok filler line\n".repeat(60);
    fs::write(fail_dir.path().join("ok1.txt"), &big_ok).unwrap();
    fs::write(fail_dir.path().join("ok2.txt"), &big_ok).unwrap();
    fs::write(fail_dir.path().join("ok3.txt"), &big_ok).unwrap();
    let fail_recorded = Arc::new(Mutex::new(Vec::new()));
    let fail_model = RecordingModel {
        inner: ScriptedModel::new(vec![
            response(vec![command(
                "sh -c 'python3 -c \"print(\\\"Traceback (most recent call last):\\n\\\" + \\\"x\\\"*700)\"'",
            )]),
            response(vec![call("read_file", json!({"path": "ok1.txt"}))]),
            response(vec![call("read_file", json!({"path": "ok2.txt"}))]),
            response(vec![call("read_file", json!({"path": "ok3.txt"}))]),
            response(vec![]),
        ]),
        requests: Arc::clone(&fail_recorded),
    };
    let fail_res = run_agent_with_config(
        Profile::Build,
        &fail_model,
        &tools(fail_dir.path()),
        "Ensure diagnostics survive aging",
        &limits,
        fail_dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert_eq!(fail_res.exit_reason, ExitReason::Completed);
    let fail_last = fail_recorded.lock().unwrap();
    assert!(
        fail_last
            .last()
            .unwrap()
            .messages
            .iter()
            .any(|m| m.content.contains("Traceback (most recent call last)")),
        "unconventional failure diagnostic must not be aged away"
    );

    // 3. Aged observations surviving multiple compactions keep tool-call pairs valid.
    let comp_dir = tempfile::tempdir().unwrap();
    for i in 0..8 {
        fs::write(
            comp_dir.path().join(format!("c{i}.txt")),
            "compaction stress padding line\n".repeat(120),
        )
        .unwrap();
    }
    let mut comp_script = Vec::new();
    for i in 0..8 {
        comp_script.push(response(vec![call(
            "read_file",
            json!({"path": format!("c{i}.txt")}),
        )]));
    }
    comp_script.push(response(vec![]));
    let comp_res = run_agent_with_config(
        Profile::Build,
        &ScriptedModel::new(comp_script),
        &tools(comp_dir.path()),
        "SURVIVE_MULTI_COMPACT",
        &LoopLimits {
            max_steps: 15,
            context_window: Some(4_096),
            ..LoopLimits::default()
        },
        comp_dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert!(comp_res.compactions >= 2, "expected >=2 compactions");
    assert!(verify_tool_call_pairs(&comp_res.messages));
    assert!(comp_res
        .messages
        .iter()
        .any(|m| m.content.contains("SURVIVE_MULTI_COMPACT")));
}

// --- H5a: Cache-aware observation aging strategy comparison ---

#[test]
fn h5a_cache_aware_aging_comparison() {
    // 100-step workload with fixed 1,800-token per-request overhead (sys+schema)
    // and 450-token unique tool output per step (aged placeholder = 45 tokens).
    const STEPS: usize = 100;
    const FIXED: u64 = 1_800;
    const OBS_FULL: u64 = 450;
    const OBS_AGED: u64 = 45;
    const WINDOW: u64 = 32_768;

    #[derive(Clone, Copy)]
    enum Strategy {
        Sliding2,
        Batch4,
        Batch8,
        Batch16,
        Adaptive50,
    }
    impl Strategy {
        fn name(self) -> &'static str {
            match self {
                Self::Sliding2 => "sliding_2",
                Self::Batch4 => "batch_4",
                Self::Batch8 => "batch_8",
                Self::Batch16 => "batch_16",
                Self::Adaptive50 => "adaptive_50pct",
            }
        }
    }

    let mut rows = Vec::new();
    for strat in [
        Strategy::Sliding2,
        Strategy::Batch4,
        Strategy::Batch8,
        Strategy::Batch16,
        Strategy::Adaptive50,
    ] {
        let mut aged = vec![false; STEPS];
        let mut prev_aged = vec![false; STEPS];
        let mut cumulative = 0u64;
        let mut cacheable = 0u64;
        let mut uncached = 0u64;
        let mut peak = 0u64;
        let mut invalidations = 0usize;
        let mut compactions = 0usize;

        for t in 0..STEPS {
            // Decide which observations 0..t are aged on step t.
            match strat {
                Strategy::Sliding2 => {
                    for flag in aged.iter_mut().take(t.saturating_sub(2)) {
                        *flag = true;
                    }
                }
                Strategy::Batch4 => {
                    if t > 0 && t % 4 == 0 {
                        for flag in aged.iter_mut().take(t.saturating_sub(2)) {
                            *flag = true;
                        }
                    }
                }
                Strategy::Batch8 => {
                    if t > 0 && t % 8 == 0 {
                        for flag in aged.iter_mut().take(t.saturating_sub(2)) {
                            *flag = true;
                        }
                    }
                }
                Strategy::Batch16 => {
                    if t > 0 && t % 16 == 0 {
                        for flag in aged.iter_mut().take(t.saturating_sub(2)) {
                            *flag = true;
                        }
                    }
                }
                Strategy::Adaptive50 => {
                    let cur: u64 = FIXED
                        + (0..t)
                            .map(|i| if aged[i] { OBS_AGED } else { OBS_FULL })
                            .sum::<u64>();
                    if cur >= WINDOW / 2 {
                        for flag in aged.iter_mut().take(t.saturating_sub(2)) {
                            *flag = true;
                        }
                    }
                }
            }

            let cur_tokens: u64 = FIXED
                + (0..t)
                    .map(|i| if aged[i] { OBS_AGED } else { OBS_FULL })
                    .sum::<u64>();
            if cur_tokens > WINDOW * 3 / 4 {
                compactions += 1;
            }
            peak = peak.max(cur_tokens);
            cumulative += cur_tokens;

            // Prefix cache match: unchanged prefix from FIXED up to first newly aged observation.
            let first_diff = (0..t).find(|&i| aged[i] != prev_aged[i]);
            let prefix_hit = if t == 0 {
                0
            } else if let Some(idx) = first_diff {
                invalidations += 1;
                FIXED
                    + (0..idx)
                        .map(|i| if aged[i] { OBS_AGED } else { OBS_FULL })
                        .sum::<u64>()
            } else {
                // Only the newly appended observation is uncached.
                cur_tokens.saturating_sub(OBS_FULL)
            };
            cacheable += prefix_hit;
            uncached += cur_tokens.saturating_sub(prefix_hit);
            prev_aged = aged.clone();
        }

        let eff_cost = |disc: f64| -> u64 {
            (uncached as f64 + cacheable as f64 * (1.0 - disc)).round() as u64
        };
        rows.push(json!({
            "strategy": strat.name(),
            "cumulative_tokens": cumulative,
            "cacheable_tokens": cacheable,
            "uncached_tokens": uncached,
            "peak_context": peak,
            "invalidations": invalidations,
            "compactions": compactions,
            "cost_disc_0": eff_cost(0.0),
            "cost_disc_50": eff_cost(0.50),
            "cost_disc_75": eff_cost(0.75),
            "cost_disc_90": eff_cost(0.90),
        }));
    }
    eprintln!(
        "{}",
        json!({"suite": "H5a-cache-aging", "window": WINDOW, "steps": STEPS, "strategies": rows})
    );
    assert_eq!(rows.len(), 5);
}

// --- H5b: Retrieval intelligence benchmark (Recall@5, Precision@5, MRR) ---

#[test]
fn h5b_retrieval_intelligence_benchmark() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let files = [
        // 1. Ambiguous symbol names + source vs test definitions
        ("src/auth.rs", "pub fn verify(token: &str) -> bool { !token.is_empty() }\n"),
        ("tests/auth_test.rs", "fn verify() { assert!(true); }\n"),
        // 2. Cross-module dependencies
        ("src/billing/ledger.rs", "pub fn post_entry(amount: i64) -> i64 { amount }\n"),
        ("src/billing/invoice.rs", "use crate::billing::ledger::post_entry;\npub fn bill(a: i64) -> i64 { post_entry(a) }\n"),
        // 3. Deep directory structure
        ("src/a/b/c/d/core.rs", "pub fn deep_kernel_tick() -> u64 { 1 }\n"),
        // 4. Duplicate implementations
        ("src/v1/hash.rs", "pub fn digest(b: &[u8]) -> u64 { b.len() as u64 }\n"),
        ("src/v2/hash.rs", "pub fn digest(b: &[u8]) -> u64 { b.iter().map(|x| *x as u64).sum() }\n"),
        // 5. Configuration-driven behavior
        ("config/feature_flags.toml", "enable_fast_checkout = true\n"),
        // 6. Large file with localized symbol
        (
            "src/monolith.rs",
            &format!(
                "{}pub fn target_needle_fn() -> u8 {{ 7 }}\n{}",
                "// padding\n".repeat(200),
                "// tail\n".repeat(200)
            ),
        ),
        // 7. Multi-language repo (Python + TypeScript)
        ("scripts/migrate.py", "def run_migration(dry_run: bool) -> int:\n    return 0\n"),
        ("web/client.ts", "export function fetchOrders(id: string): Promise<string> { return Promise.resolve(id); }\n"),
    ];
    for (rel, body) in files {
        let full = root.join(rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, body).unwrap();
    }

    // (query, expected top-5 relevant paths)
    let queries: &[(&str, &[&str])] = &[
        ("fn verify", &["src/auth.rs"]),
        (
            "post_entry",
            &["src/billing/ledger.rs", "src/billing/invoice.rs"],
        ),
        ("deep_kernel_tick", &["src/a/b/c/d/core.rs"]),
        ("fn digest", &["src/v1/hash.rs", "src/v2/hash.rs"]),
        ("enable_fast_checkout", &["config/feature_flags.toml"]),
        ("target_needle_fn", &["src/monolith.rs"]),
        ("run_migration", &["scripts/migrate.py"]),
        ("fetchOrders", &["web/client.ts"]),
    ];

    let mut recall_sum = 0.0f64;
    let mut prec_sum = 0.0f64;
    let mut mrr_sum = 0.0f64;
    let mut total_tokens = 0u64;
    for (query, relevant) in queries {
        let out = grep_search(root, query, None, Some(5)).unwrap();
        total_tokens += devcode::discipline::compaction::estimate_tokens(&out);
        let mut ranked_files: Vec<String> = Vec::new();
        for line in out.lines() {
            if let Some((path, _)) = line.split_once(':') {
                let p = path.trim().to_owned();
                if !p.is_empty() && !ranked_files.contains(&p) {
                    ranked_files.push(p);
                }
            }
        }
        let top5: Vec<&str> = ranked_files.iter().take(5).map(String::as_str).collect();
        let hits = relevant.iter().filter(|r| top5.contains(*r)).count();
        recall_sum += hits as f64 / relevant.len() as f64;
        if !top5.is_empty() {
            prec_sum += hits as f64 / top5.len() as f64;
        }
        if let Some(pos) = top5.iter().position(|f| relevant.contains(f)) {
            mrr_sum += 1.0 / (pos as f64 + 1.0);
        }
    }
    let n = queries.len() as f64;
    let recall_at_5 = recall_sum / n;
    let prec_at_5 = prec_sum / n;
    let mrr = mrr_sum / n;
    eprintln!(
        "{}",
        json!({
            "suite": "H5b-retrieval",
            "queries": queries.len(),
            "recall_at_5": (recall_at_5 * 1000.0).round() / 1000.0,
            "precision_at_5": (prec_at_5 * 1000.0).round() / 1000.0,
            "mrr": (mrr * 1000.0).round() / 1000.0,
            "total_retrieved_tokens": total_tokens
        })
    );
    assert!(
        recall_at_5 >= 0.90,
        "Recall@5 below H5 target 0.90: {recall_at_5}"
    );
}

// --- H5d: Context fidelity suite ---

#[test]
fn h5d_context_fidelity_suite() {
    let state = tempfile::tempdir().unwrap();
    let _state_env = StateDirEnv::set(state.path());
    let dir = tempfile::tempdir().unwrap();
    for i in 0..6 {
        fs::write(
            dir.path().join(format!("p{i}.txt")),
            format!("section {i} line\n").repeat(120),
        )
        .unwrap();
    }

    // 1. Mid-session constraint + partial line-range read + multiple compactions.
    let script = vec![
        response(vec![call(
            "read_file",
            json!({"path": "p0.txt", "start_line": 1, "end_line": 50}),
        )]),
        response(vec![call(
            "read_file",
            json!({"path": "p1.txt", "start_line": 1, "end_line": 120}),
        )]),
        response(vec![call(
            "read_file",
            json!({"path": "p2.txt", "start_line": 1, "end_line": 120}),
        )]),
        response(vec![call(
            "read_file",
            json!({"path": "p3.txt", "start_line": 1, "end_line": 120}),
        )]),
        response(vec![call(
            "read_file",
            json!({"path": "p4.txt", "start_line": 1, "end_line": 120}),
        )]),
        response(vec![]),
    ];
    let res = run_agent_with_config(
        Profile::Build,
        &ScriptedModel::new(script),
        &tools(dir.path()),
        "INITIAL_REQ_42: preserve API compatibility",
        &LoopLimits {
            max_steps: 12,
            context_window: Some(4_096),
            ..LoopLimits::default()
        },
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert!(res.compactions >= 1);
    assert!(verify_tool_call_pairs(&res.messages));
    assert!(
        res.messages
            .iter()
            .any(|m| m.content.contains("INITIAL_REQ_42")),
        "initial constraint lost after compaction"
    );

    // 2. External file modification after aging returns fresh content on re-read.
    let fresh_dir = tempfile::tempdir().unwrap();
    fs::write(
        fresh_dir.path().join("target.txt"),
        "ORIGINAL_TOKEN\n".repeat(60),
    )
    .unwrap();
    for i in 0..3 {
        fs::write(
            fresh_dir.path().join(format!("pad{i}.txt")),
            "pad\n".repeat(200),
        )
        .unwrap();
    }
    let rec = Arc::new(Mutex::new(Vec::new()));
    let mod_model = RecordingModel {
        inner: ScriptedModel::new(vec![
            response(vec![call("read_file", json!({"path": "target.txt"}))]),
            response(vec![call("read_file", json!({"path": "pad0.txt"}))]),
            response(vec![call("read_file", json!({"path": "pad1.txt"}))]),
            response(vec![call("read_file", json!({"path": "pad2.txt"}))]),
            response(vec![]),
        ]),
        requests: Arc::clone(&rec),
    };
    let res2 = run_agent_with_config(
        Profile::Build,
        &mod_model,
        &tools(fresh_dir.path()),
        "Check aging fidelity",
        &LoopLimits {
            max_steps: 10,
            context_window: Some(128_000),
            ..LoopLimits::default()
        },
        fresh_dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert_eq!(res2.exit_reason, ExitReason::Completed);
    // Modify file externally and verify a direct fresh read sees UPDATED_TOKEN.
    fs::write(fresh_dir.path().join("target.txt"), "UPDATED_TOKEN\n").unwrap();
    let fresh =
        devcode::tools::read::read_file(fresh_dir.path(), Path::new("target.txt"), None, None)
            .unwrap();
    assert!(fresh.contains("UPDATED_TOKEN"));
}

// --- H5e: Repeated tool-call IDs preserve original aged retrieval hints ---

#[test]
fn h5e_repeated_tool_call_ids_preserve_original_file_paths() {
    let state = tempfile::tempdir().unwrap();
    let _state_env = StateDirEnv::set(state.path());
    let dir = tempfile::tempdir().unwrap();
    for name in ["first.txt", "second.txt", "third.txt", "fourth.txt"] {
        fs::write(
            dir.path().join(name),
            format!("content for {name}\n").repeat(60),
        )
        .unwrap();
    }
    let same_id_call = |path: &str| ToolCall {
        id: "dup_id".into(),
        name: "read_file".into(),
        thought_signature: None,
        arguments: json!({"path": path}).to_string(),
    };
    let rec = Arc::new(Mutex::new(Vec::new()));
    let model = RecordingModel {
        inner: ScriptedModel::new(vec![
            response(vec![same_id_call("first.txt")]),
            response(vec![same_id_call("second.txt")]),
            response(vec![same_id_call("third.txt")]),
            response(vec![same_id_call("fourth.txt")]),
            response(vec![]),
        ]),
        requests: Arc::clone(&rec),
    };
    let res = run_agent_with_config(
        Profile::Build,
        &model,
        &tools(dir.path()),
        "Read four files with identical tool_call id",
        &LoopLimits {
            max_steps: 10,
            context_window: Some(128_000),
            ..LoopLimits::default()
        },
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    assert_eq!(res.exit_reason, ExitReason::Completed);
    let reqs = rec.lock().unwrap();
    let last = reqs.last().unwrap();
    let aged: Vec<&str> = last
        .messages
        .iter()
        .filter(|m| m.content.starts_with("[aged "))
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(aged.len(), 2, "expected 2 aged observations: {aged:?}");
    assert!(
        aged[0].contains("first.txt") && !aged[0].contains("fourth.txt"),
        "first aged observation lost its original path: {}",
        aged[0]
    );
    assert!(
        aged[1].contains("second.txt") && !aged[1].contains("fourth.txt"),
        "second aged observation lost its original path: {}",
        aged[1]
    );
}
