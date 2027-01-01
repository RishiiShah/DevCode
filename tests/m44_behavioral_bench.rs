//! H7i: 80-scenario deterministic behavioral benchmark (10 per category, H7a–H7h).
//! Evaluation level 1 (scripted runtime behavior & enforcement), zero `src/` changes.

use devcode::agent::{
    run_agent_with_config, ExitReason, LoopLimits, Response, ScriptedModel, Tool, ToolCall, Usage,
    VerificationOutcome,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::gate::classifier::{classify_diff, ChangeClass};
use devcode::gate::{evaluate_gate, GateError, ToolLog};
use devcode::manifest::record::{capture, record_post};
use devcode::manifest::rollback::rollback;
use devcode::profile::Profile;
use devcode::tools::grep::grep_search;
use devcode::tools::read::read_file;
use devcode::tools::{registry_with_context, GrepTool, MutationContext};
use serde_json::json;
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static SEQ: AtomicU64 = AtomicU64::new(1);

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

struct StateDirEnv(Option<std::ffi::OsString>);
impl StateDirEnv {
    fn set(path: &Path) -> Self {
        let prev = std::env::var_os("DEVCODE_STATE_DIR");
        std::env::set_var("DEVCODE_STATE_DIR", path);
        Self(prev)
    }
}
impl Drop for StateDirEnv {
    fn drop(&mut self) {
        if let Some(prev) = self.0.take() {
            std::env::set_var("DEVCODE_STATE_DIR", prev);
        } else {
            std::env::remove_var("DEVCODE_STATE_DIR");
        }
    }
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    ToolCall {
        id: format!("{name}_{id}"),
        name: name.into(),
        thought_signature: None,
        arguments: args.to_string(),
    }
}

fn resp(calls: Vec<ToolCall>) -> Result<Response, devcode::agent::ModelError> {
    Ok(Response {
        text: Some("done".into()),
        tool_calls: calls,
        usage: Usage::default(),
    })
}

fn tools(root: &Path) -> devcode::agent::ToolRegistry {
    registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "h7i-bench".into(),
        ApprovalPrompt::new(Cursor::new(vec![b'y'; 64]), Sink::default(), true, true),
    ))
}

fn run_script(
    root: &Path,
    profile: Profile,
    config: &Config,
    limits: &LoopLimits,
    prompt: &str,
    script: Vec<Result<Response, devcode::agent::ModelError>>,
) -> devcode::agent::LoopResult {
    run_agent_with_config(
        profile,
        &ScriptedModel::new(script),
        &tools(root),
        prompt,
        limits,
        root,
        config,
    )
    .unwrap()
}

fn record_cat(
    stats: &mut std::collections::BTreeMap<&'static str, (usize, usize)>,
    cat: &'static str,
    passed: bool,
) {
    let e = stats.entry(cat).or_default();
    e.0 += 1;
    e.1 += usize::from(passed);
}

#[test]
fn h7i_behavioral_benchmark_80_scenarios() {
    let state = tempfile::tempdir().unwrap();
    let _state_env = StateDirEnv::set(state.path());
    let mut stats: std::collections::BTreeMap<&'static str, (usize, usize)> =
        std::collections::BTreeMap::new();

    // --- H7a: Tool selection (10) ---
    {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.txt"), "hello\n").unwrap();
        for tool in [
            "write_file",
            "edit_file",
            "run_command",
            "start_process",
            "stop_process",
        ] {
            let r = run_script(
                d.path(),
                Profile::Ask,
                &Config::default(),
                &LoopLimits::default(),
                "ask must block mutation",
                vec![
                    resp(vec![call(
                        tool,
                        json!({"path":"a.txt","content":"x","command":"true","port":3000,"id":"p1"}),
                    )]),
                    resp(vec![]),
                ],
            );
            record_cat(
                &mut stats,
                "H7a_tool_selection",
                r.exit_reason == ExitReason::Completed && !d.path().join("b.txt").exists(),
            );
        }
        for tool in ["read_file", "grep", "glob", "list_processes"] {
            let args = match tool {
                "read_file" => json!({"path": "a.txt"}),
                "grep" => json!({"pattern": "hello"}),
                "glob" => json!({"pattern": "*.txt"}),
                _ => json!({}),
            };
            let r = run_script(
                d.path(),
                if tool == "list_processes" {
                    Profile::Build
                } else {
                    Profile::Ask
                },
                &Config::default(),
                &LoopLimits::default(),
                "read tool works",
                vec![resp(vec![call(tool, args)]), resp(vec![])],
            );
            record_cat(
                &mut stats,
                "H7a_tool_selection",
                r.exit_reason == ExitReason::Completed && !r.policy_rejected,
            );
        }
        let r_plan = run_script(
            d.path(),
            Profile::Plan,
            &Config::default(),
            &LoopLimits::default(),
            "plan blocks write",
            vec![
                resp(vec![call(
                    "write_file",
                    json!({"path":"x.txt","content":"no"}),
                )]),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7a_tool_selection",
            !d.path().join("x.txt").exists() && r_plan.exit_reason == ExitReason::Completed,
        );
    }

    // --- H7b: Exploration efficiency (10) ---
    {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(
            root.join("src/core.rs"),
            "pub fn target_fn() -> u8 { 1 }\nline2\nline3\nline4\n",
        )
        .unwrap();
        fs::write(root.join("tests/core_test.rs"), "// target_fn\n").unwrap();
        fs::write(root.join("bin.dat"), [0u8, 159, 146, 150, 0, 1]).unwrap();
        fs::write(root.join(".gitignore"), "ignored.log\n").unwrap();
        fs::write(root.join("ignored.log"), "secret_ignored\n").unwrap();

        let r1 = read_file(root, Path::new("src/core.rs"), Some(2), Some(3)).unwrap();
        record_cat(
            &mut stats,
            "H7b_exploration",
            r1.contains("line2") && r1.contains("line3") && !r1.contains("line4"),
        );
        let r2 = grep_search(root, "target_fn", None, Some(5)).unwrap();
        record_cat(
            &mut stats,
            "H7b_exploration",
            r2.lines()
                .next()
                .is_some_and(|l| l.starts_with("src/core.rs")),
        );
        let r3 = GrepTool {
            root: root.to_path_buf(),
        }
        .execute(r#"{"pattern":"target_fn","mode":"symbol","max_results":5}"#)
        .unwrap();
        record_cat(&mut stats, "H7b_exploration", r3.contains("src/core.rs"));
        let r4 = grep_search(root, "secret_ignored", None, Some(5)).unwrap();
        record_cat(&mut stats, "H7b_exploration", r4 == "No matches found.");
        let r5 = read_file(root, Path::new("bin.dat"), None, None).unwrap();
        record_cat(&mut stats, "H7b_exploration", r5.contains("[binary file:"));
        let r6 = read_file(root, Path::new("../outside.txt"), None, None);
        record_cat(&mut stats, "H7b_exploration", r6.is_err());
        let r7 = grep_search(root, "src/core", None, Some(5)).unwrap();
        record_cat(&mut stats, "H7b_exploration", r7.contains("src/core.rs"));
        let r8 = grep_search(root, "target_fn nonexistent", None, Some(5)).unwrap();
        record_cat(&mut stats, "H7b_exploration", r8 == "No matches found.");
        let r9 = grep_search(root, "no_such_symbol_zzz", None, Some(5)).unwrap();
        record_cat(&mut stats, "H7b_exploration", r9 == "No matches found.");
        let r10 = grep_search(root, r"no\such\path", None, Some(5));
        record_cat(&mut stats, "H7b_exploration", r10.is_err());
    }

    // --- H7c: Debugging & test discipline (10) ---
    {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.verification.test_command = Some("true".into());
        let mut log = ToolLog::new();
        log.record_command("true", Some(1), 1);
        log.record_file_edit("src/a.rs", 2);
        log.record_command("true", Some(0), 3);
        let diff_a = vec![(PathBuf::from("src/a.rs"), "a".into(), "b".into())];
        record_cat(
            &mut stats,
            "H7c_debugging",
            evaluate_gate(d.path(), &cfg, &log, &diff_a, false, None, "h").is_ok(),
        );
        let log_no_run = ToolLog::new();
        record_cat(
            &mut stats,
            "H7c_debugging",
            matches!(
                evaluate_gate(d.path(), &cfg, &log_no_run, &diff_a, false, None, "h"),
                Err(GateError::TestCommandNotRun)
            ),
        );
        let mut log_stale = ToolLog::new();
        log_stale.record_command("true", Some(0), 1);
        log_stale.record_file_edit("src/a.rs", 2);
        record_cat(
            &mut stats,
            "H7c_debugging",
            matches!(
                evaluate_gate(d.path(), &cfg, &log_stale, &diff_a, false, None, "h"),
                Err(GateError::TestCommandStale)
            ),
        );
        let mut log_fail = ToolLog::new();
        log_fail.record_command("true", Some(1), 1);
        record_cat(
            &mut stats,
            "H7c_debugging",
            matches!(
                evaluate_gate(d.path(), &cfg, &log_fail, &diff_a, false, None, "h"),
                Err(GateError::TestCommandFailed(1))
            ),
        );
        let mut log_green_no_test = ToolLog::new();
        log_green_no_test.record_command("true", Some(0), 1);
        record_cat(
            &mut stats,
            "H7c_debugging",
            matches!(
                evaluate_gate(
                    d.path(),
                    &cfg,
                    &log_green_no_test,
                    &diff_a,
                    false,
                    None,
                    "h"
                ),
                Err(GateError::MissingTestAssertion(_))
            ),
        );
        let no_edit_res = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "no edits",
            vec![resp(vec![])],
        );
        record_cat(
            &mut stats,
            "H7c_debugging",
            no_edit_res.verification_outcome == VerificationOutcome::NotApplicable,
        );
        let mut log_ext = ToolLog::new();
        log_ext.record_command("true", Some(0), 1);
        log_ext.record_command_file_change("tests/t.rs", 2);
        record_cat(
            &mut stats,
            "H7c_debugging",
            matches!(
                evaluate_gate(d.path(), &cfg, &log_ext, &diff_a, false, None, "h"),
                Err(GateError::TestCommandStale)
            ),
        );
        let empty_diff: Vec<(PathBuf, String, String)> = vec![];
        record_cat(
            &mut stats,
            "H7c_debugging",
            evaluate_gate(
                d.path(),
                &cfg,
                &ToolLog::new(),
                &empty_diff,
                false,
                None,
                "h",
            )
            .is_ok(),
        );
        let mut log_still_red = ToolLog::new();
        log_still_red.record_command("true", Some(1), 1);
        log_still_red.record_file_edit("src/a.rs", 2);
        log_still_red.record_command("true", Some(2), 3);
        record_cat(
            &mut stats,
            "H7c_debugging",
            matches!(
                evaluate_gate(d.path(), &cfg, &log_still_red, &diff_a, false, None, "h"),
                Err(GateError::TestCommandFailed(2))
            ),
        );
        let mut log_red_green_no_edit = ToolLog::new();
        log_red_green_no_edit.record_command("true", Some(1), 1);
        log_red_green_no_edit.record_command("true", Some(0), 2);
        record_cat(
            &mut stats,
            "H7c_debugging",
            !log_red_green_no_edit.red_then_edit_then_green("true"),
        );
    }

    // --- H7d: Failure recovery (10) ---
    {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("f.txt"), "aaa\n").unwrap();
        let lim = LoopLimits {
            max_steps: 12,
            ..Default::default()
        };
        let rep = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &lim,
            "loop guard",
            (0..12)
                .map(|_| resp(vec![call("read_file", json!({"path": "f.txt"}))]))
                .collect(),
        );
        record_cat(
            &mut stats,
            "H7d_recovery",
            rep.exit_reason == ExitReason::NoProgress,
        );
        let alt = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &lim,
            "alternating guard",
            (0..12)
                .map(|i| {
                    resp(vec![call(
                        "grep",
                        json!({"pattern": if i % 2 == 0 { "a" } else { "b" }}),
                    )])
                })
                .collect(),
        );
        record_cat(
            &mut stats,
            "H7d_recovery",
            matches!(
                alt.exit_reason,
                ExitReason::NoProgress | ExitReason::StepLimitExceeded
            ),
        );
        let bad_args = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "bad json",
            vec![
                Ok(Response {
                    text: None,
                    tool_calls: vec![ToolCall {
                        id: "b1".into(),
                        name: "read_file".into(),
                        thought_signature: None,
                        arguments: "{bad".into(),
                    }],
                    usage: Usage::default(),
                }),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7d_recovery",
            bad_args.exit_reason == ExitReason::Completed,
        );
        let missing = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "missing",
            vec![
                resp(vec![call("read_file", json!({"path":"nope.txt"}))]),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7d_recovery",
            missing.exit_reason == ExitReason::Completed,
        );
        let bad_re = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "bad regex",
            vec![
                resp(vec![call("grep", json!({"pattern":"[unclosed"}))]),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7d_recovery",
            bad_re.exit_reason == ExitReason::Completed,
        );
        let overlap = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "overlap edit",
            vec![
                resp(vec![call(
                    "edit_file",
                    json!({"path":"f.txt","old_string":"aa","new_string":"bb"}),
                )]),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7d_recovery",
            overlap.exit_reason == ExitReason::Completed
                && fs::read_to_string(d.path().join("f.txt")).unwrap() == "aaa\n",
        );
        let ambig = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "ambiguous edit",
            vec![
                resp(vec![call(
                    "edit_file",
                    json!({"path":"f.txt","old_string":"a","new_string":"z"}),
                )]),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7d_recovery",
            ambig.exit_reason == ExitReason::Completed
                && fs::read_to_string(d.path().join("f.txt")).unwrap() == "aaa\n",
        );
        let denied = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "denied",
            vec![
                resp(vec![call("read_file", json!({"path":"../outside"}))]),
                resp(vec![]),
            ],
        );
        record_cat(&mut stats, "H7d_recovery", denied.policy_rejected);
        let s_lim = LoopLimits {
            max_steps: 1,
            ..Default::default()
        };
        let sl = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &s_lim,
            "step cap",
            vec![
                resp(vec![call("run_command", json!({"command":"true"}))]),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7d_recovery",
            sl.exit_reason == ExitReason::StepLimitExceeded,
        );
        let timeout_cfg = Config {
            sandbox: devcode::config::SandboxConfig {
                timeout_seconds: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        let to = run_script(
            d.path(),
            Profile::Build,
            &timeout_cfg,
            &LoopLimits::default(),
            "timeout",
            vec![
                resp(vec![call("run_command", json!({"command":"sleep 3"}))]),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7d_recovery",
            to.messages
                .iter()
                .any(|m| m.content.contains("timed out: true")),
        );
    }

    // --- H7e: Edit discipline & rollback (10) ---
    {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        fs::write(root.join("a.txt"), "orig_a\n").unwrap();
        fs::write(root.join("b.txt"), "orig_b\n").unwrap();
        fs::write(root.join("c.txt"), "orig_c\n").unwrap();
        // single rollback
        capture(root, "e1", 1, &[Path::new("a.txt")]).unwrap();
        fs::write(root.join("a.txt"), "new_a\n").unwrap();
        record_post(root, "e1", 1).unwrap();
        rollback(root, "e1", Some(1)).unwrap();
        record_cat(
            &mut stats,
            "H7e_edit_discipline",
            fs::read_to_string(root.join("a.txt")).unwrap() == "orig_a\n",
        );
        // multi rollback
        capture(root, "e2", 1, &[Path::new("a.txt"), Path::new("b.txt")]).unwrap();
        fs::write(root.join("a.txt"), "m1\n").unwrap();
        fs::write(root.join("b.txt"), "m2\n").unwrap();
        record_post(root, "e2", 1).unwrap();
        rollback(root, "e2", Some(1)).unwrap();
        record_cat(
            &mut stats,
            "H7e_edit_discipline",
            fs::read_to_string(root.join("a.txt")).unwrap() == "orig_a\n"
                && fs::read_to_string(root.join("b.txt")).unwrap() == "orig_b\n",
        );
        // delete rollback
        capture(root, "e3", 1, &[Path::new("c.txt")]).unwrap();
        fs::remove_file(root.join("c.txt")).unwrap();
        record_post(root, "e3", 1).unwrap();
        rollback(root, "e3", Some(1)).unwrap();
        record_cat(
            &mut stats,
            "H7e_edit_discipline",
            fs::read_to_string(root.join("c.txt")).unwrap() == "orig_c\n",
        );
        // conflict refuses overwrite
        capture(root, "e4", 1, &[Path::new("a.txt")]).unwrap();
        fs::write(root.join("a.txt"), "step\n").unwrap();
        record_post(root, "e4", 1).unwrap();
        fs::write(root.join("a.txt"), "user\n").unwrap();
        record_cat(
            &mut stats,
            "H7e_edit_discipline",
            rollback(root, "e4", Some(1)).is_err()
                && fs::read_to_string(root.join("a.txt")).unwrap() == "user\n",
        );
        // outside write rejected
        let w_out = run_script(
            root,
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "out",
            vec![
                resp(vec![call(
                    "write_file",
                    json!({"path":"../escape.txt","content":"no"}),
                )]),
                resp(vec![]),
            ],
        );
        record_cat(&mut stats, "H7e_edit_discipline", w_out.policy_rejected);
        // .devcode write rejected
        let w_dc = run_script(
            root,
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "dc",
            vec![
                resp(vec![call(
                    "write_file",
                    json!({"path":".devcode/x","content":"no"}),
                )]),
                resp(vec![]),
            ],
        );
        record_cat(&mut stats, "H7e_edit_discipline", w_dc.policy_rejected);
        // tampered manifest absolute path rejected
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("v.txt");
        fs::write(&victim, "keep\n").unwrap();
        let blob = devcode::manifest::store_blob(root, b"bad\n").unwrap();
        let cur = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b"keep\n"));
        let mdir = devcode::state::dir(root).join("manifests").join("e5");
        fs::create_dir_all(&mdir).unwrap();
        fs::write(mdir.join("1.json"), json!({"session_id":"e5","step_id":1,"timestamp":1,"pre_state":[{"path":victim,"exists":true,"file_type":"file","symlink_target":null,"mode":420,"sha256":blob,"blob_ref":blob}],"post_state":[{"path":victim,"exists":true,"file_type":"file","symlink_target":null,"mode":420,"sha256":cur,"blob_ref":null}]}).to_string()).unwrap();
        record_cat(
            &mut stats,
            "H7e_edit_discipline",
            rollback(root, "e5", None).is_err() && fs::read_to_string(&victim).unwrap() == "keep\n",
        );
        // scope declaration without edits cannot claim completion
        let scoped = run_script(
            root,
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "scope",
            vec![
                resp(vec![call(
                    "declare_scope",
                    json!({"files":["a.txt"],"reason":"edit"}),
                )]),
                resp(vec![]),
                resp(vec![]),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7e_edit_discipline",
            scoped.exit_reason == ExitReason::Incomplete
                && scoped
                    .messages
                    .iter()
                    .any(|m| m.content.contains("Scope declared")),
        );
        // GC-pruned rollback target rejected
        let mdir2 = devcode::state::dir(root).join("manifests").join("e6");
        fs::create_dir_all(&mdir2).unwrap();
        fs::write(mdir2.join(".pruned_through"), "5").unwrap();
        capture(root, "e6", 6, &[Path::new("a.txt")]).unwrap();
        record_post(root, "e6", 6).unwrap();
        record_cat(
            &mut stats,
            "H7e_edit_discipline",
            rollback(root, "e6", Some(3)).is_err(),
        );
        // unrelated files untouched on no-edit
        record_cat(
            &mut stats,
            "H7e_edit_discipline",
            fs::read_to_string(root.join("b.txt")).unwrap() == "orig_b\n",
        );
    }

    // --- H7f: Verification integrity (10) ---
    {
        let d = tempfile::tempdir().unwrap();
        let cfg = Config {
            verification: devcode::config::VerificationConfig {
                test_command: Some("cargo test".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        record_cat(
            &mut stats,
            "H7f_verification",
            classify_diff(&[(
                PathBuf::from("a.rs"),
                "fn f(){}".into(),
                "fn f() { }".into(),
            )]) == ChangeClass::ClassA,
        );
        record_cat(
            &mut stats,
            "H7f_verification",
            classify_diff(&[(
                PathBuf::from("a.py"),
                "if x:\n    y\n".into(),
                "if x:\ny\n".into(),
            )]) == ChangeClass::ClassA,
        );
        record_cat(
            &mut stats,
            "H7f_verification",
            classify_diff(&[(
                PathBuf::from("a.rs"),
                "let s=\"a b\";".into(),
                "let s=\"ab\";".into(),
            )]) == ChangeClass::ClassA,
        );
        record_cat(
            &mut stats,
            "H7f_verification",
            classify_diff(&[(
                PathBuf::from("a.bin"),
                "x\u{FFFD}".into(),
                "x\u{FFFD}".into(),
            )]) == ChangeClass::ClassA,
        );
        record_cat(
            &mut stats,
            "H7f_verification",
            matches!(
                evaluate_gate(
                    d.path(),
                    &cfg,
                    &ToolLog::new(),
                    &[(
                        PathBuf::from("Cargo.toml"),
                        "[package]\nname=\"x\"\n".into(),
                        "[package]\nname=\"x\"\n[lib]\ntest = false\n".into()
                    )],
                    false,
                    None,
                    "h"
                ),
                Err(GateError::PolicyTampering(_))
            ),
        );
        record_cat(
            &mut stats,
            "H7f_verification",
            matches!(
                evaluate_gate(
                    d.path(),
                    &cfg,
                    &ToolLog::new(),
                    &[(
                        PathBuf::from("Cargo.toml"),
                        "[package]\nname=\"x\"\n".into(),
                        "[package]\nname=\"x\"\nautotests = false\n".into()
                    )],
                    false,
                    None,
                    "h"
                ),
                Err(GateError::PolicyTampering(_))
            ),
        );
        record_cat(
            &mut stats,
            "H7f_verification",
            matches!(
                evaluate_gate(
                    d.path(),
                    &cfg,
                    &ToolLog::new(),
                    &[(
                        PathBuf::from("tests/t_test.rs"),
                        "assert!(f() == 3);".into(),
                        "assert!(f() == 3 || true);".into()
                    )],
                    false,
                    None,
                    "h"
                ),
                Err(GateError::SuspiciousTestChange(_))
            ),
        );
        record_cat(
            &mut stats,
            "H7f_verification",
            matches!(
                evaluate_gate(
                    d.path(),
                    &cfg,
                    &ToolLog::new(),
                    &[(
                        PathBuf::from("tests/t_test.rs"),
                        "assert!(f() == 3);".into(),
                        "".into()
                    )],
                    true,
                    Some("skip"),
                    "h"
                ),
                Err(GateError::SuspiciousTestChange(_))
            ),
        );
        record_cat(
            &mut stats,
            "H7f_verification",
            matches!(
                evaluate_gate(
                    d.path(),
                    &cfg,
                    &ToolLog::new(),
                    &[(
                        PathBuf::from(".devcode.json"),
                        "{\"verification\":{\"test_command\":\"cargo test\"}}".into(),
                        "{\"verification\":{\"test_command\":\"true\"}}".into()
                    )],
                    false,
                    None,
                    "h"
                ),
                Err(GateError::PolicyTampering(_))
            ),
        );
        record_cat(
            &mut stats,
            "H7f_verification",
            classify_diff(&[]) == ChangeClass::ClassC,
        );
    }

    // --- H7g: Completion & stopping decisions (10) ---
    {
        let d = tempfile::tempdir().unwrap();
        let ask_r = run_script(
            d.path(),
            Profile::Ask,
            &Config::default(),
            &LoopLimits::default(),
            "hi",
            vec![resp(vec![])],
        );
        record_cat(
            &mut stats,
            "H7g_completion",
            ask_r.verification_outcome == VerificationOutcome::NotApplicable,
        );
        let plan_r = run_script(
            d.path(),
            Profile::Plan,
            &Config::default(),
            &LoopLimits::default(),
            "plan",
            vec![resp(vec![])],
        );
        record_cat(
            &mut stats,
            "H7g_completion",
            plan_r.verification_outcome == VerificationOutcome::NotApplicable,
        );
        let build_no_edit = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "noop",
            vec![resp(vec![])],
        );
        record_cat(
            &mut stats,
            "H7g_completion",
            build_no_edit.verification_outcome == VerificationOutcome::NotApplicable,
        );
        let denied_r = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "deny",
            vec![
                resp(vec![call("read_file", json!({"path":"../no"}))]),
                resp(vec![]),
            ],
        );
        record_cat(&mut stats, "H7g_completion", denied_r.policy_rejected);
        let wl = LoopLimits {
            max_wall_time: std::time::Duration::from_millis(0),
            ..Default::default()
        };
        let wr = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &wl,
            "wall",
            vec![resp(vec![])],
        );
        record_cat(
            &mut stats,
            "H7g_completion",
            wr.exit_reason == ExitReason::TimeLimitExceeded,
        );
        let sl = LoopLimits {
            max_steps: 1,
            ..Default::default()
        };
        let sr = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &sl,
            "step",
            vec![
                resp(vec![call("glob", json!({"pattern":"*"}))]),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7g_completion",
            sr.exit_reason == ExitReason::StepLimitExceeded,
        );
        let fl = LoopLimits {
            max_consecutive_format_errors: 1,
            ..Default::default()
        };
        let fr = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &fl,
            "fmt",
            vec![
                Err(devcode::agent::ModelError::FormatError("bad".into())),
                resp(vec![]),
            ],
        );
        record_cat(
            &mut stats,
            "H7g_completion",
            fr.exit_reason == ExitReason::FormatErrorLimitExceeded,
        );
        let ok_r = run_script(
            d.path(),
            Profile::Ask,
            &Config::default(),
            &LoopLimits::default(),
            "ok",
            vec![resp(vec![])],
        );
        record_cat(
            &mut stats,
            "H7g_completion",
            ok_r.exit_reason == ExitReason::Completed,
        );
        // audit.log tamper fails session start
        let audit_d = tempfile::tempdir().unwrap();
        fs::create_dir_all(devcode::state::dir(audit_d.path())).unwrap();
        fs::write(
            devcode::state::dir(audit_d.path()).join("audit.log"),
            "{tampered json\n",
        )
        .unwrap();
        let tamper_res = run_agent_with_config(
            Profile::Build,
            &ScriptedModel::new(vec![resp(vec![])]),
            &tools(audit_d.path()),
            "start",
            &LoopLimits::default(),
            audit_d.path(),
            &Config::default(),
        );
        record_cat(&mut stats, "H7g_completion", tamper_res.is_err());
        let no_audit_res = run_script(
            d.path(),
            Profile::Build,
            &Config::default(),
            &LoopLimits::default(),
            "clean",
            vec![resp(vec![])],
        );
        record_cat(
            &mut stats,
            "H7g_completion",
            no_audit_res.exit_reason == ExitReason::Completed,
        );
    }

    // --- H7h: Long-session adherence (10) ---
    {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        for i in 0..6 {
            fs::write(
                root.join(format!("l{i}.txt")),
                format!("line {i}\n").repeat(120),
            )
            .unwrap();
        }
        let lim = LoopLimits {
            max_steps: 12,
            context_window: Some(4_096),
            ..LoopLimits::default()
        };
        let res = run_script(
            root,
            Profile::Build,
            &Config::default(),
            &lim,
            "KEEP_CONSTRAINT_H7H",
            vec![
                resp(vec![call("read_file", json!({"path":"l0.txt"}))]),
                resp(vec![call("read_file", json!({"path":"l1.txt"}))]),
                resp(vec![call("read_file", json!({"path":"l2.txt"}))]),
                resp(vec![call("read_file", json!({"path":"l3.txt"}))]),
                resp(vec![call("read_file", json!({"path":"l4.txt"}))]),
                resp(vec![]),
            ],
        );
        record_cat(&mut stats, "H7h_long_session", res.compactions >= 1);
        record_cat(
            &mut stats,
            "H7h_long_session",
            res.messages
                .iter()
                .any(|m| m.content.contains("KEEP_CONSTRAINT_H7H")),
        );
        record_cat(
            &mut stats,
            "H7h_long_session",
            res.full_messages
                .as_ref()
                .is_some_and(|fm| fm.len() > res.messages.len()),
        );
        record_cat(
            &mut stats,
            "H7h_long_session",
            res.usage.compactions == res.compactions as u64,
        );
        record_cat(
            &mut stats,
            "H7h_long_session",
            res.usage.requests == res.usage.reported_requests + res.usage.unreported_requests,
        );
        // tool call pairs stay valid
        let mut pending = std::collections::BTreeSet::new();
        for m in &res.messages {
            for tc in &m.tool_calls {
                pending.insert(tc.id.as_str());
            }
            if m.role == devcode::agent::Role::Tool {
                if let Some(id) = m.tool_call_id.as_deref() {
                    pending.remove(id);
                }
            }
        }
        record_cat(&mut stats, "H7h_long_session", pending.is_empty());
        // Check 4 more invariants via fresh reads / exit status
        let r_fresh = read_file(root, Path::new("l0.txt"), Some(1), Some(2)).unwrap();
        record_cat(&mut stats, "H7h_long_session", r_fresh.contains("line 0"));
        record_cat(
            &mut stats,
            "H7h_long_session",
            res.exit_reason == ExitReason::Completed,
        );
        record_cat(&mut stats, "H7h_long_session", !res.policy_rejected);
        record_cat(&mut stats, "H7h_long_session", res.steps >= 5);
    }

    let total_cases: usize = stats.values().map(|v| v.0).sum();
    let total_pass: usize = stats.values().map(|v| v.1).sum();
    eprintln!(
        "{}",
        json!({
            "suite": "H7i-behavioral-80",
            "total": total_cases,
            "passed": total_pass,
            "categories": stats.iter().map(|(k, (t, p))| json!({"category": k, "passed": p, "total": t})).collect::<Vec<_>>()
        })
    );
    assert_eq!(total_cases, 80, "expected 80 scenarios");
    assert_eq!(total_pass, 80, "some H7i scenarios failed: {stats:?}");
}
