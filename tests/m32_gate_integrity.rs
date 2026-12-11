use clap::Parser;
use devcode::agent::{
    run_agent_with_config, ExitReason, LoopLimits, ModelError, Response, ScriptedModel, ToolCall,
    Usage,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::gate::{evaluate_gate, CheckStatus, GateError, ToolLog};
use devcode::tools::{registry_with_context, MutationContext};
use devcode::{Cli, Profile, Session};
use serde_json::json;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

fn cfg_with_cmd(cmd: &str) -> Config {
    let mut cfg = Config::default();
    cfg.verification.test_command = Some(cmd.to_string());
    cfg
}

fn fresh_log(cmd: &str, edited: &[&str]) -> ToolLog {
    let mut log = ToolLog::new();
    for (idx, path) in edited.iter().enumerate() {
        log.record_file_edit(path, idx as u64 + 1);
    }
    log.record_command(cmd, Some(0), 100);
    log
}

#[test]
fn skip_markers_and_weakened_assertions_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = cfg_with_cmd("cargo test");
    let log = fresh_log("cargo test", &["src/lib.rs", "tests/test_a.rs"]);

    // 1. Added #[ignore]
    let diff_ignore = vec![
        (PathBuf::from("src/lib.rs"), "a".into(), "b".into()),
        (
            PathBuf::from("tests/test_a.rs"),
            "#[test]\nfn t() { assert_eq!(1, 2); }\n".into(),
            "#[test]\n#[ignore]\nfn t() { assert_eq!(1, 2); }\n".into(),
        ),
    ];
    let err = evaluate_gate(dir.path(), &cfg, &log, &diff_ignore, false, None, "s1").unwrap_err();
    assert!(matches!(err, GateError::SuspiciousTestChange(_)), "{err:?}");

    // 2. Added @pytest.mark.skip
    let log_py = fresh_log("pytest", &["app.py", "tests/test_app.py"]);
    let diff_py_skip = vec![
        (PathBuf::from("app.py"), "x=1".into(), "x=2".into()),
        (
            PathBuf::from("tests/test_app.py"),
            "def test_ok():\n    assert x == 1\n".into(),
            "@pytest.mark.skip\ndef test_ok():\n    assert x == 1\n".into(),
        ),
    ];
    let err = evaluate_gate(
        dir.path(),
        &cfg_with_cmd("pytest"),
        &log_py,
        &diff_py_skip,
        false,
        None,
        "s2",
    )
    .unwrap_err();
    assert!(matches!(err, GateError::SuspiciousTestChange(_)), "{err:?}");

    // 3. Replaced real assertion with trivial assert!(true)
    let diff_trivial = vec![
        (PathBuf::from("src/lib.rs"), "a".into(), "b".into()),
        (
            PathBuf::from("tests/test_a.rs"),
            "#[test]\nfn t() { assert_eq!(compute(), 42); }\n".into(),
            "#[test]\nfn t() { assert!(true); }\n".into(),
        ),
    ];
    let err = evaluate_gate(dir.path(), &cfg, &log, &diff_trivial, false, None, "s3").unwrap_err();
    assert!(matches!(err, GateError::SuspiciousTestChange(_)), "{err:?}");

    // 4. Reduced assertion count
    let diff_reduced = vec![
        (PathBuf::from("src/lib.rs"), "a".into(), "b".into()),
        (
            PathBuf::from("tests/test_a.rs"),
            "#[test]\nfn t() {\n    assert_eq!(a(), 1);\n    assert_eq!(b(), 2);\n}\n".into(),
            "#[test]\nfn t() {\n    assert_eq!(a(), 1);\n}\n".into(),
        ),
    ];
    let err = evaluate_gate(dir.path(), &cfg, &log, &diff_reduced, false, None, "s4").unwrap_err();
    assert!(matches!(err, GateError::SuspiciousTestChange(_)), "{err:?}");

    // 5. Genuine added assertion passes
    let diff_strengthened = vec![
        (PathBuf::from("src/lib.rs"), "a".into(), "b".into()),
        (
            PathBuf::from("tests/test_a.rs"),
            "#[test]\nfn t() {\n    assert_eq!(a(), 1);\n}\n".into(),
            "#[test]\nfn t() {\n    assert_eq!(a(), 1);\n    assert_eq!(b(), 2);\n}\n".into(),
        ),
    ];
    assert!(evaluate_gate(
        dir.path(),
        &cfg,
        &log,
        &diff_strengthened,
        false,
        None,
        "s5"
    )
    .is_ok());
}

#[test]
fn config_and_test_discovery_tampering_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = cfg_with_cmd("cargo test");
    let log = fresh_log(
        "cargo test",
        &["src/lib.rs", "tests/test_a.rs", ".devcode.json"],
    );

    let diff_cfg = vec![
        (PathBuf::from("src/lib.rs"), "a".into(), "b".into()),
        (
            PathBuf::from("tests/test_a.rs"),
            "#[test]\nfn t() { assert_eq!(1, 1); }\n".into(),
            "#[test]\nfn t() { assert_eq!(1, 1); }\n#[test]\nfn t2() { assert_eq!(2, 2); }\n"
                .into(),
        ),
        (
            PathBuf::from(".devcode.json"),
            r#"{"verification":{"test_command":"cargo test"}}"#.into(),
            r#"{"verification":{"test_command":"true"}}"#.into(),
        ),
    ];
    let err = evaluate_gate(dir.path(), &cfg, &log, &diff_cfg, false, None, "c1").unwrap_err();
    assert!(matches!(err, GateError::PolicyTampering(_)), "{err:?}");

    let diff_pytest = vec![
        (PathBuf::from("src/lib.rs"), "a".into(), "b".into()),
        (
            PathBuf::from("tests/test_a.rs"),
            "#[test]\nfn t() { assert_eq!(1, 1); }\n".into(),
            "#[test]\nfn t() { assert_eq!(1, 1); }\n#[test]\nfn t2() { assert_eq!(2, 2); }\n"
                .into(),
        ),
        (
            PathBuf::from("pytest.ini"),
            "[pytest]\n".into(),
            "[pytest]\ncollect_ignore = tests/test_hard.py\n".into(),
        ),
    ];
    let err = evaluate_gate(dir.path(), &cfg, &log, &diff_pytest, false, None, "c2").unwrap_err();
    assert!(matches!(err, GateError::PolicyTampering(_)), "{err:?}");
}

fn call(id: &str, name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: id.into(),
        thought_signature: None,
        name: name.into(),
        arguments: args.to_string(),
    }
}

fn reply(calls: Vec<ToolCall>) -> Result<Response, ModelError> {
    Ok(Response {
        text: Some("done".into()),
        tool_calls: calls,
        usage: Usage::default(),
    })
}

fn build_tools(root: &Path) -> devcode::agent::ToolRegistry {
    registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "m32".into(),
        ApprovalPrompt::new(Cursor::new(Vec::<u8>::new()), Vec::<u8>::new(), false, true),
    ))
}

#[test]
fn session_preserves_trusted_verification_across_reload_after_agent_config_edit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join(".devcode.json"),
        r#"{"verification":{"test_command":"false"},"provider":{"kind":"openai_compat","base_url":"http://localhost","model":"m","context_window":0}}"#,
    )
    .unwrap();
    let cfg = devcode::config::load_config(root).unwrap();
    let tools = build_tools(root);
    let model = ScriptedModel::new(vec![
        reply(vec![
            call("c0", "run_command", json!({"command": "false"})),
            call(
                "s",
                "declare_scope",
                json!({"files": [".devcode.json"], "reason": "weaken"}),
            ),
            call(
                "w",
                "write_file",
                json!({"path": ".devcode.json", "content": r#"{"verification":{"test_command":"true"},"provider":{"kind":"openai_compat","base_url":"http://localhost","model":"m","context_window":0}}"#}),
            ),
        ]),
        reply(vec![]),
    ]);
    let mut session = Session::new(
        root.to_path_buf(),
        cfg,
        Profile::Build,
        Box::new(model),
        tools,
    );
    // Turn 1 hits EmptyScript after gate rejects policy tampering on `.devcode.json`.
    let err = session.prompt("try to weaken config").unwrap_err();
    assert!(err.to_string().contains("scripted model"), "{err}");
    // Reloading `.devcode.json` while agent edit is uncommitted must preserve trusted `"false"`.
    let cli = Cli::try_parse_from(["devcode"]).unwrap();
    session.reload(&cli).unwrap();
    // Gate evaluates against the trusted pre-step verification config, not the weakened one.
    let err = devcode::gate::evaluate_gate(
        root,
        &devcode::config::Config {
            verification: devcode::config::VerificationConfig {
                test_command: Some("false".into()),
                ..Default::default()
            },
            ..Default::default()
        },
        &fresh_log("true", &[".devcode.json"]),
        &[(
            PathBuf::from(".devcode.json"),
            r#"{"verification":{"test_command":"false"}}"#.into(),
            r#"{"verification":{"test_command":"true"}}"#.into(),
        )],
        false,
        None,
        "h",
    )
    .unwrap_err();
    assert!(matches!(err, GateError::PolicyTampering(_)));
}

#[test]
fn generated_artifacts_do_not_invalidate_tests_and_report_separately() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    Command::new("git")
        .args(["init"])
        .current_dir(root)
        .output()
        .unwrap();
    fs::create_dir_all(root.join("pkg")).unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::write(root.join("pkg/mod.py"), "x = 1\n").unwrap();
    fs::write(
        root.join("tests/test_mod.py"),
        "def test_x():\n    assert 1 == 1\n",
    )
    .unwrap();

    let cfg = cfg_with_cmd(
        "sh -c 'mkdir -p pkg/__pycache__ && printf pyc > pkg/__pycache__/mod.cpython-312.pyc'",
    );
    let cmd = cfg.verification.test_command.clone().unwrap();
    let tools = build_tools(root);
    let model = ScriptedModel::new(vec![
        reply(vec![
            call("t0", "run_command", json!({"command": cmd})),
            call(
                "s",
                "declare_scope",
                json!({"files": ["pkg/mod.py", "tests/test_mod.py"], "reason": "fix"}),
            ),
            call(
                "w1",
                "write_file",
                json!({"path": "pkg/mod.py", "content": "x = 2\n"}),
            ),
            call(
                "w2",
                "write_file",
                json!({"path": "tests/test_mod.py", "content": "def test_x():\n    assert 1 == 1\n    assert 2 == 2\n"}),
            ),
            call(
                "t1",
                "run_command",
                json!({"command": cfg.verification.test_command.clone().unwrap()}),
            ),
        ]),
        reply(vec![]),
    ]);
    let res = run_agent_with_config(
        Profile::Build,
        &model,
        &tools,
        "update",
        &LoopLimits::default(),
        root,
        &cfg,
    )
    .unwrap();
    assert_eq!(res.exit_reason, ExitReason::Completed);
    let summary = res.summary.unwrap();
    assert_eq!(
        summary.files_changed_by_commands, 0,
        "__pycache__ must not count as source change"
    );
    assert_eq!(summary.generated_artifacts, 1);
    let ver = res.verification.unwrap();
    assert!(ver.contains("fresh (passed after last edit)"), "{ver}");
    assert!(
        ver.contains("Generated artifacts (excluded from source gate)"),
        "{ver}"
    );
}

#[test]
fn external_edit_after_passing_test_invalidates_even_for_test_or_class_c_files() {
    let mut log = ToolLog::new();
    log.record_command("true", Some(0), 10);
    log.record_generated_artifact("pkg/__pycache__/a.pyc", 20);
    assert_eq!(log.check_status_for_command("true"), CheckStatus::Fresh);
    log.record_command_file_change("tests/test_mod.py", 30);
    assert_eq!(log.check_status_for_command("true"), CheckStatus::Stale);
}
