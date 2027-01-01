use devcode::config::{load_config, parse_config, Config};
use std::process::Command as ProcessCommand;

#[test]
fn test_cli_version_flag_via_binary() {
    let binary = env!("CARGO_BIN_EXE_devcode");
    let output = ProcessCommand::new(binary)
        .arg("--version")
        .output()
        .expect("failed to execute binary");

    assert!(output.status.success(), "devcode --version should exit 0");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("devcode") && stdout.contains("0.1.0"),
        "stdout should contain devcode and version 0.1.0, got: {stdout}"
    );
}

#[test]
fn test_cli_unknown_flag_exits_2() {
    let binary = env!("CARGO_BIN_EXE_devcode");
    let output = ProcessCommand::new(binary)
        .arg("--unknown-flag")
        .output()
        .expect("failed to execute binary");

    assert_eq!(
        output.status.code(),
        Some(2),
        "unknown flag should exit with code 2"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unexpected argument") || stderr.contains("unknown"),
        "stderr should mention unexpected argument, got: {stderr}"
    );
}

#[test]
fn test_cli_missing_configuration_and_manifest() {
    let binary = env!("CARGO_BIN_EXE_devcode");

    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let output_root = ProcessCommand::new(binary)
        .arg("prompt")
        .current_dir(root.path())
        .env("DEVCODE_CONFIG_DIR", config.path())
        .env_remove("NVIDIA_API_KEY")
        .output()
        .expect("failed to execute binary");
    assert_eq!(output_root.status.code(), Some(1));
    let stderr_root = String::from_utf8_lossy(&output_root.stderr);
    assert!(stderr_root.contains("devcode auth login"));

    let output_rollback = ProcessCommand::new(binary)
        .arg("rollback")
        .current_dir(root.path())
        .output()
        .expect("failed to execute binary");
    assert_eq!(output_rollback.status.code(), Some(1));
    let stderr_rollback = String::from_utf8_lossy(&output_rollback.stderr);
    assert!(stderr_rollback.contains("no manifest found"));

    let output_rollback_step = ProcessCommand::new(binary)
        .args(["rollback", "--step", "3"])
        .current_dir(root.path())
        .output()
        .expect("failed to execute binary");
    assert_eq!(output_rollback_step.status.code(), Some(1));
    let stderr_rollback_step = String::from_utf8_lossy(&output_rollback_step.stderr);
    assert!(stderr_rollback_step.contains("no manifest found"));
}

#[test]
fn test_config_missing_file_gives_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = load_config(dir.path()).expect("missing config should return defaults");
    assert_eq!(cfg, Config::default());
}

#[test]
fn test_config_valid_file() {
    let dir = tempfile::tempdir().unwrap();
    let json_content = r#"{
        "verification": {
            "test_command": "cargo test",
            "test_globs": ["custom_tests/**/*.rs"]
        },
        "sandbox": {
            "timeout_seconds": 60
        }
    }"#;
    std::fs::write(dir.path().join(".devcode.json"), json_content).unwrap();
    let cfg = load_config(dir.path()).expect("valid config should parse");
    assert_eq!(cfg.verification.test_command.as_deref(), Some("cargo test"));
    assert_eq!(cfg.verification.test_globs, vec!["custom_tests/**/*.rs"]);
    // An explicit limit holds for the test command too.
    assert_eq!(cfg.sandbox.command_timeout_seconds(false), 60);
    assert_eq!(cfg.sandbox.command_timeout_seconds(true), 60);
    let unset = Config::default().sandbox;
    assert_eq!(unset.command_timeout_seconds(false), 30);
    assert_eq!(unset.command_timeout_seconds(true), 600);
}

#[test]
fn test_config_unknown_field_names_the_field() {
    let json_root = r#"{
        "unexpected_field": "val"
    }"#;
    let err_root = parse_config(json_root).unwrap_err();
    let msg_root = err_root.to_string();
    assert!(
        msg_root.contains("unexpected_field"),
        "error should name unexpected_field: {msg_root}"
    );

    let json_verif = r#"{
        "verification": {
            "unknown_verif_prop": 123
        }
    }"#;
    let err_verif = parse_config(json_verif).unwrap_err();
    let msg_verif = err_verif.to_string();
    assert!(
        msg_verif.contains("unknown_verif_prop"),
        "error should name unknown_verif_prop: {msg_verif}"
    );

    let json_sandbox = r#"{
        "sandbox": {
            "extra_sandbox_option": true
        }
    }"#;
    let err_sandbox = parse_config(json_sandbox).unwrap_err();
    let msg_sandbox = err_sandbox.to_string();
    assert!(
        msg_sandbox.contains("extra_sandbox_option"),
        "error should name extra_sandbox_option: {msg_sandbox}"
    );
}

#[test]
fn test_config_wrong_type() {
    let json_wrong_type = r#"{
        "sandbox": {
            "timeout_seconds": "not-an-integer"
        }
    }"#;
    let err = parse_config(json_wrong_type).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("invalid type"),
        "error should indicate invalid type: {msg}"
    );
}
