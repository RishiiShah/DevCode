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

#[test]
fn startup_reports_why_the_cleanup_stopped() {
    let root = tempfile::tempdir().unwrap();
    let private = tempfile::tempdir().unwrap();
    let devcode = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_devcode"))
            .current_dir(root.path())
            .env("DEVCODE_STATE_DIR", private.path().join("state"))
            .env("DEVCODE_CONFIG_DIR", private.path().join("config"))
            .env("DEVCODE_CREDENTIALS_STORE", "file")
            .stdin(std::process::Stdio::null())
            .args(args)
            .output()
            .unwrap()
    };
    let clean = devcode(&["--plain"]);
    let stderr = String::from_utf8_lossy(&clean.stderr);
    assert!(!stderr.contains("cleanup"), "{stderr}");

    let project = devcode::state::dir(root.path());
    let state = private
        .path()
        .join("state/projects")
        .join(project.file_name().unwrap());
    let recovery = state.join("recovery/old");
    std::fs::create_dir_all(&recovery).unwrap();

    // Another DevCode at work is a normal reason to skip the cleanup.
    let lock = std::fs::File::create(state.join("gc.lock")).unwrap();
    lock.lock_shared().unwrap();
    let busy = devcode(&["--plain"]);
    let stderr = String::from_utf8_lossy(&busy.stderr);
    assert!(!stderr.contains("cleanup"), "{stderr}");
    assert!(!devcode(&["gc"]).status.success());
    drop(lock);

    std::fs::write(recovery.join("7.json"), "{\"files\":{\"a").unwrap();
    let blocked = devcode(&["--plain"]);
    let stderr = String::from_utf8_lossy(&blocked.stderr);
    assert!(blocked.status.success(), "{stderr}");
    assert!(
        stderr.contains("state cleanup stopped") && stderr.contains("7.json"),
        "{stderr}"
    );
}
