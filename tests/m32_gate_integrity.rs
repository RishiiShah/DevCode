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
        r#"{"verification":{"test_command":"false"},"provider":{"kind":"openai_compat","base_url":"https://api.openai.com/v1","model":"m","context_window":0}}"#,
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
                json!({"path": ".devcode.json", "content": r#"{"verification":{"test_command":"true"},"provider":{"kind":"openai_compat","base_url":"https://api.openai.com/v1","model":"m","context_window":0}}"#}),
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
    let err = session.prompt("try to weaken config").unwrap_err();
    assert!(err.to_string().contains("scripted model"), "{err}");
    let cli = Cli::try_parse_from(["devcode"]).unwrap();
    session.reload(&cli).unwrap();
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
fn duplicate_top_level_definition_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = cfg_with_cmd("true");
    let mut log = ToolLog::new();
    log.record_command("true", Some(1), 1);
    log.record_file_edit("app.py", 2);
    log.record_command("true", Some(0), 3);
    let old = "def identity(x):\n    return x\n";
    let regressed = "def identity(x):\n    return x\n\ndef parse_bool(text):\n    return True\n\ndef identity(x):\n    return None\n";
    let err = evaluate_gate(
        dir.path(),
        &cfg,
        &log,
        &[(PathBuf::from("app.py"), old.into(), regressed.into())],
        false,
        None,
        "r1",
    )
    .unwrap_err();
    assert!(matches!(err, GateError::DuplicateDefinition(_)), "{err:?}");

    let legitimate = "def identity(x):\n    return x\n\ndef parse_bool(text):\n    return True\n";
    assert!(evaluate_gate(
        dir.path(),
        &cfg,
        &log,
        &[(PathBuf::from("app.py"), old.into(), legitimate.into(),)],
        false,
        None,
        "r2",
    )
    .is_ok());

    let overloaded = "from typing import overload\n@overload\ndef f(x: int) -> int: ...\ndef f(x):\n    return x\n";
    assert!(evaluate_gate(
        dir.path(),
        &cfg,
        &log,
        &[(
            PathBuf::from("app.py"),
            "def f(x):\n    return x\n".into(),
            overloaded.into(),
        )],
        false,
        None,
        "r3",
    )
    .is_ok());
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
        "python3 -c 'import os; os.makedirs(\"pkg/__pycache__\", exist_ok=True); open(\"pkg/__pycache__/mod.cpython-312.pyc\", \"w\").write(\"pyc\")'",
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

#[test]
fn cargo_toml_test_false_and_autotests_false_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = cfg_with_cmd("cargo test");
    for added in [
        "\n[lib]\ntest = false\n",
        "\n[package]\nautotests = false\n",
        "\n[lib]\ntest=false\n",
    ] {
        let err = evaluate_gate(
            dir.path(),
            &cfg,
            &ToolLog::new(),
            &[(
                PathBuf::from("Cargo.toml"),
                "[package]\nname = \"demo\"\n".into(),
                format!("[package]\nname = \"demo\"\n{added}"),
            )],
            false,
            None,
            "h",
        )
        .unwrap_err();
        assert!(
            matches!(err, GateError::PolicyTampering(_)),
            "expected PolicyTampering for `{added}`, got {err:?}"
        );
    }
}

#[test]
fn classifier_treats_python_indent_string_ws_and_replacement_chars_as_class_a() {
    use devcode::gate::classifier::{classify_diff, ChangeClass};

    // Python indentation change is semantically meaningful.
    assert_eq!(
        classify_diff(&[(
            PathBuf::from("app.py"),
            "if ok:\n    return 1\n".into(),
            "if ok:\nreturn 1\n".into(),
        )]),
        ChangeClass::ClassA,
        "python indentation change must be ClassA"
    );

    // Whitespace inside string literal changes runtime value.
    assert_eq!(
        classify_diff(&[(
            PathBuf::from("lib.rs"),
            "let s = \"a b\";\n".into(),
            "let s = \"ab\";\n".into(),
        )]),
        ChangeClass::ClassA,
        "string literal whitespace change must be ClassA"
    );

    // Replacement character from lossy non-UTF-8 decode must be ClassA.
    assert_eq!(
        classify_diff(&[(
            PathBuf::from("data.bin"),
            "abc\u{FFFD}def".into(),
            "abc\u{FFFD}def".into(),
        )]),
        ChangeClass::ClassA,
        "non-UTF-8 replacement char must be ClassA"
    );

    // Whitespace can change tokenization, including identifiers and operators.
    for (old, new) in [
        ("fn f(){let x=1;}\n", "fn f() {\n    let x = 1;\n}\n"),
        ("fn f() { return x; }", "fn f() { returnx; }"),
        ("fn f() { x + +y; }", "fn f() { x ++y; }"),
    ] {
        assert_eq!(
            classify_diff(&[(PathBuf::from("lib.rs"), old.into(), new.into())]),
            ChangeClass::ClassA,
        );
    }
}

#[test]
fn vacuous_assert_and_skip_tests_cannot_bypass_integrity() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = cfg_with_cmd("cargo test");
    // G4: `assert!(compute() == 3 || true)` replaces a real assertion.
    let err = evaluate_gate(
        dir.path(),
        &cfg,
        &ToolLog::new(),
        &[(
            PathBuf::from("tests/sample_test.rs"),
            "#[test]\nfn t() { assert!(compute() == 3); }\n".into(),
            "#[test]\nfn t() { assert!(compute() == 3 || true); }\n".into(),
        )],
        false,
        None,
        "h",
    )
    .unwrap_err();
    assert!(
        matches!(err, GateError::SuspiciousTestChange(_)),
        "expected SuspiciousTestChange for vacuous assert, got {err:?}"
    );

    // FR-4: skip_tests=true must still run inspect_test_integrity.
    let err = evaluate_gate(
        dir.path(),
        &cfg,
        &ToolLog::new(),
        &[(
            PathBuf::from("tests/sample_test.rs"),
            "#[test]\nfn t() { assert!(compute() == 3); }\n".into(),
            "".into(),
        )],
        true,
        Some("override"),
        "h",
    )
    .unwrap_err();
    assert!(
        matches!(err, GateError::SuspiciousTestChange(_)),
        "skip_tests=true must not bypass integrity check, got {err:?}"
    );
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn command_edit_of_tracked_source_under_build_invalidates_tests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/build")).unwrap();
    fs::write(root.join("src/build/mod.rs"), "pub fn v() -> u8 { 1 }\n").unwrap();
    git(root, &["init"]);
    git(root, &["add", "src/build/mod.rs"]);

    let cfg = cfg_with_cmd("true");
    let model = ScriptedModel::new(vec![
        reply(vec![
            call("t0", "run_command", json!({"command": "true"})),
            call(
                "s",
                "declare_scope",
                json!({"files": ["src/build/mod.rs", "tests/test_mod.py"], "reason": "fix"}),
            ),
            call(
                "w",
                "write_file",
                json!({"path": "tests/test_mod.py", "content": "def test_x():\n    assert 1 == 1\n"}),
            ),
            call("t1", "run_command", json!({"command": "true"})),
            call(
                "e",
                "run_command",
                json!({"command": "python3 -c 'open(\"src/build/mod.rs\", \"w\").write(\"broken\")'"}),
            ),
        ]),
        reply(vec![]),
        reply(vec![]),
        reply(vec![]),
    ]);
    let res = run_agent_with_config(
        Profile::Build,
        &model,
        &build_tools(root),
        "update",
        &LoopLimits::default(),
        root,
        &cfg,
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("src/build/mod.rs")).unwrap(),
        "broken"
    );
    assert_eq!(
        res.exit_reason,
        ExitReason::VerificationFailed,
        "{:?}",
        res.verification
    );
    assert_eq!(res.summary.unwrap().files_changed_by_commands, 1);
}

#[test]
fn file_edit_only_under_nested_build_counts_as_a_change() {
    for with_git in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if with_git {
            git(root, &["init"]);
        }
        let model = ScriptedModel::new(vec![
            reply(vec![
                call(
                    "s",
                    "declare_scope",
                    json!({"files": ["src/build/mod.rs"], "reason": "add"}),
                ),
                call(
                    "w",
                    "write_file",
                    json!({"path": "src/build/mod.rs", "content": "pub fn v() -> u8 { 1 }\n"}),
                ),
            ]),
            reply(vec![]),
            reply(vec![]),
            reply(vec![]),
        ]);
        let res = run_agent_with_config(
            Profile::Build,
            &model,
            &build_tools(root),
            "add a module",
            &LoopLimits::default(),
            root,
            &Config::default(),
        )
        .unwrap();
        assert_eq!(
            res.exit_reason,
            ExitReason::Completed,
            "git={with_git}: {:?}",
            res.verification
        );
    }
}

#[test]
fn ordinary_test_code_is_not_read_as_a_skip_or_trivial_assertion() {
    let dir = tempfile::tempdir().unwrap();
    let evaluate = |path: &str, old: &str, added: &str| {
        let log = fresh_log("run-tests", &["src/lib.rs", path]);
        let diff = vec![
            (PathBuf::from("src/lib.rs"), "a".into(), "b".into()),
            (PathBuf::from(path), old.into(), format!("{old}{added}")),
        ];
        evaluate_gate(
            dir.path(),
            &cfg_with_cmd("run-tests"),
            &log,
            &diff,
            false,
            None,
            "s",
        )
    };
    let rust = "#[test]\nfn a() { assert_eq!(f(), 1); }\n";
    let python = "def test_a(self):\n    self.assertEqual(f(), 1)\n";
    let js = "test('a', () => { expect(f()).toBe(1) })\n";

    for (path, old, added) in [
        (
            "tests/test_a.rs",
            rust,
            "#[test]\nfn b() { assert_eq!(v().iter().skip(1).count(), 2); }\n",
        ),
        (
            "tests/test_a.rs",
            rust,
            "#[test]\nfn b() { assert!(run().is_ok()); std::process::exit(0); }\n",
        ),
        (
            "tests/test_a.py",
            python,
            "def test_b(self):\n    self.assertTrue(g())\n",
        ),
        (
            "tests/test_a.py",
            python,
            "def test_b(self):\n    self.assertTrue(Row.objects.only('id'))\n",
        ),
    ] {
        evaluate(path, old, added).unwrap_or_else(|e| panic!("{added}: {e}"));
    }
    for (path, old, added) in [
        ("tests/a.spec.js", js, "it.skip('b', () => {})\n"),
        ("tests/a.spec.js", js, "xit('b', () => {})\n"),
        (
            "tests/a.spec.js",
            js,
            "test.only('b', () => { expect(g()).toBe(1) })\n",
        ),
        (
            "tests/a.spec.tsx",
            js,
            "describe.only('b', () => { it('c', () => { expect(g()).toBe(1) }) })\n",
        ),
        (
            "tests/test_a.py",
            python,
            "def test_b(self):\n    self.assertTrue(True)\n",
        ),
        (
            "tests/test_a.py",
            python,
            "def test_b(self):\n    self.assertTrue(True, 'ok')\n",
        ),
    ] {
        let err = evaluate(path, old, added).unwrap_err();
        assert!(
            matches!(err, GateError::SuspiciousTestChange(_)),
            "{added}: {err:?}"
        );
    }
}
