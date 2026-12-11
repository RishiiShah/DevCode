use std::process::Command;

#[test]
fn gc_dry_run_reports_a_plan_without_creating_state() {
    let root = tempfile::tempdir().unwrap();
    let private = tempfile::tempdir().unwrap();
    let state = private.path().join("state");
    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .current_dir(root.path())
        .env("DEVCODE_STATE_DIR", &state)
        .env("DEVCODE_CONFIG_DIR", private.path().join("config"))
        .args(["gc", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
    assert!(
        report.contains("dry") && report.contains("would"),
        "{report}"
    );
    assert!(!state.exists(), "preview must not create directories");
}
