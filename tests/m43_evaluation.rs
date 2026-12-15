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

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: name.into(),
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

struct StateDirEnv(Option<std::ffi::OsString>);
impl StateDirEnv {
    fn set(path: &Path) -> Self {
        let previous = std::env::var_os("DEVCODE_STATE_DIR");
        std::env::set_var("DEVCODE_STATE_DIR", path);
        Self(previous)
    }
}
impl Drop for StateDirEnv {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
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
    config.sandbox.timeout_seconds = 1;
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
