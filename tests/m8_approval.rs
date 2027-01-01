#![cfg_attr(not(unix), allow(unused_imports))]
use devcode::approval::{
    apply_guarded_file_edit, check_shell_command, execute_guarded_command, ApprovalPrompt,
    CommandCheck,
};
use devcode::cli::{Cli, Command as CliCommand};
use devcode::config::Config;
use devcode::gate::{evaluate_gate, GateError, ToolLog};
use devcode::manifest::rollback_latest;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

fn init_git_repo(path: &Path) {
    Command::new("git")
        .args(["init"])
        .current_dir(path)
        .output()
        .expect("git init failed");
    Command::new("git")
        .args(["config", "user.name", "DevCode Test"])
        .current_dir(path)
        .output()
        .expect("git config user.name failed");
    Command::new("git")
        .args(["config", "user.email", "test@devcode.test"])
        .current_dir(path)
        .output()
        .expect("git config user.email failed");
}

#[test]
fn timed_out_command_is_not_a_passing_test() {
    let temp = tempfile::tempdir().unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let cmd = "sleep 30 &";
    let result =
        execute_guarded_command(temp.path(), cmd, "timeout", 1, 1, &mut prompt, &mut log).unwrap();
    assert!(result.timed_out);
    assert_ne!(
        log.check_status_for_command(cmd),
        devcode::gate::CheckStatus::Fresh
    );
}

#[test]
fn oversized_post_command_file_can_be_rolled_back() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("a"), "original").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    execute_guarded_command(
        temp.path(),
        "python3 -c 'open(\"a\",\"wb\").write(b\"x\" * 11000000)'",
        "large",
        1,
        10,
        &mut prompt,
        &mut log,
    )
    .unwrap();
    devcode::manifest::rollback(temp.path(), "large", None).unwrap();
    assert_eq!(fs::read(temp.path().join("a")).unwrap(), b"original");
}

#[test]
fn failed_post_snapshot_preserves_recovery_data() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("a"), "original").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let error = execute_guarded_command(
        temp.path(),
        "python3 -c 'from pathlib import Path; [Path(str(i)).touch() for i in range(5001)]'",
        "recovery",
        1,
        30,
        &mut prompt,
        &mut log,
    )
    .unwrap_err();
    assert!(error.to_string().contains("recovery snapshot retained"));
    let snapshot: devcode::manifest::GuardSetSnapshot = serde_json::from_slice(
        &fs::read(devcode::state::dir(temp.path()).join("recovery/recovery/1.json")).unwrap(),
    )
    .unwrap();
    let hash = snapshot.files[Path::new("a")].sha256.as_ref().unwrap();
    assert_eq!(
        devcode::manifest::read_blob(temp.path(), hash).unwrap(),
        b"original"
    );
    let recovered = devcode::manifest::recover_snapshot(temp.path(), "recovery", 1).unwrap();
    assert_eq!(fs::read(recovered.join("a")).unwrap(), b"original");
    assert!(devcode::manifest::recover_snapshot(temp.path(), "recovery", 1).is_err());
}

#[cfg(unix)]
#[test]
fn a_socket_in_the_workspace_does_not_block_commands() {
    // A socket path has a short length limit, which the default temp folder of macOS can exceed.
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    fs::write(temp.path().join("a"), "original").unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(temp.path().join("s")).unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let cmd = "mkfifo p && python3 -c 'open(\"a\", \"w\").write(\"changed\")'";
    let result =
        execute_guarded_command(temp.path(), cmd, "socket", 1, 10, &mut prompt, &mut log).unwrap();
    assert_eq!(result.exit_code, Some(0), "{}", result.stdout_stderr);
    devcode::manifest::rollback(temp.path(), "socket", None).unwrap();
    assert_eq!(fs::read(temp.path().join("a")).unwrap(), b"original");
}

#[test]
fn find_delete_is_reconciled_and_rolled_back() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("victim"), "original").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"yes\n"), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let result = execute_guarded_command(
        temp.path(),
        "find . -name victim -delete",
        "find",
        1,
        5,
        &mut prompt,
        &mut log,
    )
    .unwrap();
    assert_eq!(
        result.reconciled.unwrap().deleted,
        vec![PathBuf::from("victim")]
    );
    devcode::manifest::rollback(temp.path(), "find", None).unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("victim")).unwrap(),
        "original"
    );
}

#[cfg(unix)]
#[test]
fn shell_symlink_deletion_restores_original_target() {
    let temp = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("missing-target", temp.path().join("link")).unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    execute_guarded_command(
        temp.path(),
        "python3 -c 'import os; os.unlink(\"link\")'",
        "link",
        1,
        5,
        &mut prompt,
        &mut log,
    )
    .unwrap();
    devcode::manifest::rollback(temp.path(), "link", None).unwrap();
    assert_eq!(
        fs::read_link(temp.path().join("link")).unwrap(),
        PathBuf::from("missing-target")
    );
}

#[test]
fn test_lexical_guard_table_test_25_cases() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let guard_set = vec![
        PathBuf::from("src/lib.rs"),
        PathBuf::from("src/main.rs"),
        PathBuf::from("tests/m1_scaffold.rs"),
        PathBuf::from("file.txt"),
    ];

    let cases = vec![
        ("echo \">\"", "Allowed"),
        ("grep \">\" file.txt", "Allowed"),
        ("ls -la", "Allowed"),
        ("cargo test", "Allowed"),
        ("cargo build > target/build.log", "Allowed"),
        ("echo hi > .devcode/tamper", "Denied"),
        ("echo hi >> .devcode/audit.log", "Denied"),
        ("echo hi > .DevCode/foo", "Denied"),
        ("cmd &> .devcode/log", "Denied"),
        ("cmd >| .devcode/log", "Denied"),
        ("cat file > .devcode/state.json", "Denied"),
        ("cmd 2> .devcode/err.log", "Denied"),
        ("echo foo > src/lib.rs", "Denied"),
        ("echo bar >> tests/m1_scaffold.rs", "Denied"),
        ("echo text > file.txt", "Denied"),
        ("echo hello > ./src/lib.rs", "Denied"),
        ("cat <<EOF\necho hello > .devcode/test\nEOF", "Allowed"),
        (
            "cat <<EOF1 <<EOF2\n> in body 1\nEOF1\n> in body 2\nEOF2",
            "Allowed",
        ),
        ("cat <<-EOF\n\t> .devcode/bad\nEOF", "Allowed"),
        ("cat <<'EOF'\necho > .devcode/tamper\nEOF", "Allowed"),
        ("cat <<\"EOF\"\necho > src/lib.rs\nEOF", "Allowed"),
        ("cat <<EOF > .devcode/bad\nhello\nEOF", "Denied"),
        (
            "cat <<EOF1 <<EOF2 > .devcode/bad\nbody1\nEOF1\nbody2\nEOF2",
            "Denied",
        ),
        ("echo hi | tee .devcode/bad", "Denied"),
        ("echo hi | tee src/lib.rs", "Denied"),
        ("cp file.txt .devcode/file.txt", "Denied"),
        ("cp file.txt src/lib.rs", "Denied"),
        ("mv file.txt .devcode/file.txt", "Denied"),
        ("mv file.txt src/lib.rs", "Denied"),
        ("rm -rf target/", "Ask"),
        ("rm file.txt", "Ask"),
        ("mv target/a target/b", "Ask"),
        ("sed -i 's/a/b/' temp.txt", "Ask"),
        ("sed -i.bak 's/a/b/' temp.txt", "Ask"),
        ("git clean -fd", "Ask"),
        ("git checkout -- file.txt", "Ask"),
        ("git restore file.txt", "Ask"),
        ("git reset --hard HEAD", "Ask"),
        ("git stash", "Ask"),
        ("git status", "Allowed"),
        ("git diff", "Allowed"),
        (
            "python3 -c \"open('src/lib.rs', 'w').write('foo')\"",
            "Allowed",
        ),
    ];

    assert!(
        cases.len() >= 25,
        "Table test must contain at least 25 command strings, got {}",
        cases.len()
    );

    for (cmd, expected) in cases {
        let result = check_shell_command(cmd, root, &guard_set);
        match expected {
            "Allowed" => {
                assert_eq!(
                    result,
                    CommandCheck::Allowed,
                    "Expected Allowed for command: {:?}",
                    cmd
                );
            }
            "Denied" => {
                assert!(
                    matches!(result, CommandCheck::Denied(_)),
                    "Expected Denied for command: {:?}, got: {:?}",
                    cmd,
                    result
                );
            }
            "Ask" => {
                assert!(
                    matches!(result, CommandCheck::Ask(_)),
                    "Expected Ask for command: {:?}, got: {:?}",
                    cmd,
                    result
                );
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn test_approval_flow_piped_stdin_once_always_reject() {
    {
        let input = Cursor::new(b"once\n");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, true, false);

        let res = prompt
            .request_edit("file.txt", "old", "new")
            .expect("prompt failed");
        assert!(res, "expected approved once");
        assert!(
            !prompt.always_approved,
            "always_approved should remain false"
        );
    }

    {
        let input = Cursor::new(b"always\n");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, true, false);

        let res1 = prompt
            .request_edit("file1.txt", "old", "new")
            .expect("prompt failed");
        assert!(res1, "expected approved");
        assert!(prompt.always_approved, "always_approved should now be true");

        let res2 = prompt
            .request_edit("file2.txt", "old", "new")
            .expect("prompt failed");
        assert!(res2, "expected auto-approved via always_approved");
    }

    {
        let input = Cursor::new(b"reject\n");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, true, false);

        let res = prompt
            .request_edit("file.txt", "old", "new")
            .expect("prompt failed");
        assert!(!res, "expected rejected");
    }

    {
        let input = Cursor::new(b"");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, false, false);

        let res = prompt
            .request_edit("file.txt", "old", "new")
            .expect("prompt failed");
        assert!(!res, "expected rejected without TTY");
        let out_str = String::from_utf8_lossy(&output);
        assert!(out_str.contains("Edits rejected: no TTY"));
    }

    {
        let input = Cursor::new(b"");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, false, true);

        let res = prompt
            .request_edit("file.txt", "old", "new")
            .expect("prompt failed");
        assert!(res, "expected approved with --yes");
    }

    {
        let input = Cursor::new(b"y\n");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, true, true);

        let res = prompt
            .request_command("rm -rf target/", "destructive pattern")
            .expect("prompt failed");
        assert!(res, "expected approved for destructive command");
        let out_str = String::from_utf8_lossy(&output);
        assert!(out_str.contains("Destructive command detected"));
    }

    {
        let input = Cursor::new(b"");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, false, true);

        let res = prompt
            .request_command("rm -rf target/", "destructive pattern")
            .expect("prompt failed");
        assert!(!res, "expected denied without TTY");
        let out_str = String::from_utf8_lossy(&output);
        assert!(out_str.contains("Destructive command rejected: no TTY"));
    }
}

#[cfg(unix)]
#[test]
fn test_scripted_run_reconcile_and_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);

    let tracked_file = root.join("tracked.txt");
    fs::write(&tracked_file, "original 12345\n").unwrap();

    let test_dir = root.join("tests");
    fs::create_dir_all(&test_dir).unwrap();
    let test_file = test_dir.join("test_app.rs");
    fs::write(&test_file, "// test file\n").unwrap();

    Command::new("git")
        .args(["add", "."])
        .current_dir(root)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(root)
        .output()
        .unwrap();

    let mut cfg = Config::default();
    cfg.verification.test_command = Some("true".to_string());

    let mut tool_log = ToolLog::new();
    tool_log.record_file_edit("tests/test_app.rs", 50);
    tool_log.record_command("true", Some(0), 100);

    let diff = vec![(
        PathBuf::from("tests/test_app.rs"),
        "// test file\n".to_string(),
        "// test file updated\n".to_string(),
    )];

    let initial_gate = evaluate_gate(root, &cfg, &tool_log, &diff, false, None, "diff_sha_1");
    assert!(
        initial_gate.is_ok(),
        "initial gate check should pass, got: {:?}",
        initial_gate
    );

    let input = Cursor::new(b"");
    let mut output = Vec::new();
    let mut prompt = ApprovalPrompt::new(input, &mut output, true, true);

    let python_cmd = "python3 -c \"open('tracked.txt', 'w').write('tampered by python\\n')\"";
    let cmd_res = execute_guarded_command(
        root,
        python_cmd,
        "test_session_python",
        1,
        30,
        &mut prompt,
        &mut tool_log,
    )
    .expect("command execution failed");

    assert_eq!(cmd_res.exit_code, Some(0));
    let reconciled = cmd_res.reconciled.expect("reconcile should be present");
    assert_eq!(reconciled.modified, vec![PathBuf::from("tracked.txt")]);

    let mutated_content = fs::read_to_string(&tracked_file).unwrap();
    assert_eq!(mutated_content, "tampered by python\n");

    let post_mutate_gate = evaluate_gate(root, &cfg, &tool_log, &diff, false, None, "diff_sha_2");
    assert!(
        matches!(post_mutate_gate, Err(GateError::TestCommandStale)),
        "gate must be invalidated after shell mutation, got: {:?}",
        post_mutate_gate
    );

    let rollback_rep =
        rollback_latest(root, None).expect("rollback_latest should successfully roll back");
    assert_eq!(
        rollback_rep.restored_paths,
        vec![PathBuf::from("tracked.txt")]
    );

    let restored_content = fs::read_to_string(&tracked_file).unwrap();
    assert_eq!(restored_content, "original 12345\n");
}

#[cfg(unix)]
#[test]
fn test_cli_rollback_subcommand_execution() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);

    let file_path = root.join("tracked.txt");
    fs::write(&file_path, "pre-step content\n").unwrap();

    let mut tool_log = ToolLog::new();
    let input = Cursor::new(b"");
    let mut output = Vec::new();
    let mut prompt = ApprovalPrompt::new(input, &mut output, true, true);

    let python_cmd = "python3 -c \"open('tracked.txt', 'w').write('new content\\n')\"";
    let _ = execute_guarded_command(
        root,
        python_cmd,
        "cli_rollback_session",
        1,
        30,
        &mut prompt,
        &mut tool_log,
    )
    .unwrap();

    assert_eq!(fs::read_to_string(&file_path).unwrap(), "new content\n");

    let old_cwd = std::env::current_dir().unwrap();
    std::env::set_current_dir(root).unwrap();

    let cli = Cli {
        directory: None,
        provider: None,
        profile: devcode::Profile::Build,
        yes: false,
        skip_tests: false,
        trace: false,
        plain: false,
        no_alt_screen: false,
        output: None,
        continue_last: false,
        resume: None,
        command: Some(CliCommand::Rollback { step: None }),
        prompt: None,
    };

    let run_res = devcode::run(cli);
    std::env::set_current_dir(old_cwd).unwrap();

    assert!(run_res.is_ok(), "devcode::run rollback should succeed");
    assert_eq!(
        fs::read_to_string(&file_path).unwrap(),
        "pre-step content\n"
    );
}

#[test]
fn test_guarded_file_edit_workflow() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);

    let rel_path = Path::new("src/code.rs");
    let mut tool_log = ToolLog::new();

    {
        let input = Cursor::new(b"reject\n");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, true, false);

        let res = apply_guarded_file_edit(
            root,
            rel_path,
            "let x = 1;\n",
            "edit_session",
            1,
            &mut prompt,
            &mut tool_log,
        )
        .unwrap();

        assert!(!res, "edit should have been rejected");
        assert!(!root.join(rel_path).exists());
    }

    {
        let input = Cursor::new(b"once\n");
        let mut output = Vec::new();
        let mut prompt = ApprovalPrompt::new(input, &mut output, true, false);

        let res = apply_guarded_file_edit(
            root,
            rel_path,
            "let x = 1;\n",
            "edit_session",
            1,
            &mut prompt,
            &mut tool_log,
        )
        .unwrap();

        assert!(res, "edit should have been approved");
        assert_eq!(
            fs::read_to_string(root.join(rel_path)).unwrap(),
            "let x = 1;\n"
        );
    }
}

#[test]
fn pip_installs_preserve_environment_and_failure_status() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "pip3 install pygame 2>&1 | tail -5 || true",
        "pip3 install --break-system-packages pygame",
        ".venv/bin/python -m pip install pygame || true",
        "python3 -m venv .venv && .venv/bin/pip install pygame 2>&1 | tail",
        "python3 -m pip install --user pygame",
    ] {
        assert!(matches!(check(cmd), CommandCheck::Denied(_)), "{cmd}");
    }
    for cmd in [
        ".venv/bin/python -m pip install pygame",
        "python3 -m venv .venv && .venv/bin/pip install pygame",
        "echo 'pip install --break-system-packages'",
        "pip3 list | head",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn guarded_shell_requires_virtualenv_for_pip() {
    let temp = tempfile::tempdir().unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let result = execute_guarded_command(
        temp.path(),
        r#"test "$PIP_REQUIRE_VIRTUALENV" = 1"#,
        "pip",
        1,
        5,
        &mut prompt,
        &mut ToolLog::new(),
    )
    .unwrap();
    assert_eq!(result.exit_code, Some(0));
}

#[test]
fn git_global_flags_do_not_bypass_destructive_check() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "git -C . clean -fdx",
        "git -c core.autocrlf=false reset --hard",
        "git --git-dir .git restore .",
        "git --work-tree . stash",
        "git -C src checkout -- main.rs",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Ask(_)),
            "expected Ask for `{cmd}`, got {:?}",
            check(cmd)
        );
    }
}

#[test]
fn powershell_scripts_require_explicit_approval() {
    let root = tempfile::tempdir().unwrap();
    for command in [
        "powershell.exe -NoProfile -Command 'Remove-Item x'",
        "pwsh -Command 'Write-Output x'",
    ] {
        assert!(matches!(
            check_shell_command(command, root.path(), &[]),
            CommandCheck::Ask(_)
        ));
    }
}

#[test]
fn command_execution_flags_require_approval() {
    let dir = tempfile::tempdir().unwrap();
    for cmd in [
        "rg --pre sh pattern file",
        "rg --pre=sh pattern file",
        "find . -exec sh {} +",
        "find . -execdir sh {} +",
        "find . -name victim -delete",
    ] {
        assert!(
            matches!(
                check_shell_command(cmd, dir.path(), &[]),
                CommandCheck::Ask(_)
            ),
            "{cmd}"
        );
    }
    assert_eq!(
        check_shell_command("rg pattern file", dir.path(), &[]),
        CommandCheck::Allowed
    );
}

#[test]
fn guarded_edit_detects_concurrent_user_edit_during_prompt() {
    struct RacingWriter {
        target: std::path::PathBuf,
        mutated: bool,
    }
    impl std::io::Write for RacingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if !self.mutated {
                self.mutated = true;
                fs::write(&self.target, "user concurrent edit\n")?;
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("file.txt");
    fs::write(&target, "original\n").unwrap();

    let writer = RacingWriter {
        target: target.clone(),
        mutated: false,
    };
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"y\n"), writer, true, false);
    let res = apply_guarded_file_edit(
        temp.path(),
        Path::new("file.txt"),
        "agent\n",
        "race-sess",
        1,
        &mut prompt,
        &mut ToolLog::new(),
    );
    assert!(
        res.is_err(),
        "concurrent edit during approval prompt must fail with conflict: {res:?}"
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "user concurrent edit\n"
    );
}

#[test]
fn readonly_command_succeeds_over_snapshot_budget() {
    let temp = tempfile::tempdir().unwrap();
    let sub = temp.path().join("many");
    fs::create_dir_all(&sub).unwrap();
    for i in 0..=devcode::manifest::MAX_GUARD_SET_FILES {
        fs::write(sub.join(format!("f_{i}.txt")), "x").unwrap();
    }
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let res = execute_guarded_command(
        temp.path(),
        "ls many",
        "ro-over-budget",
        1,
        5,
        &mut prompt,
        &mut ToolLog::new(),
    );
    assert!(
        res.is_ok(),
        "strictly read-only command must not be blocked by snapshot budget: {res:?}"
    );
    assert_eq!(res.unwrap().exit_code, Some(0));

    // Chained mutating command disguised as read-only must still be snapshotted (and blocked over budget).
    let sneaky = execute_guarded_command(
        temp.path(),
        "ls many; touch pwned.txt",
        "ro-sneaky",
        2,
        5,
        &mut prompt,
        &mut ToolLog::new(),
    );
    assert!(
        sneaky.is_err(),
        "chained command must NOT skip snapshot budget: {sneaky:?}"
    );
    assert!(!temp.path().join("pwned.txt").exists());
}

#[test]
fn lexical_guard_blocks_low_severity_bypasses_s1_to_s7() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        // S1: quoted credentials and oauth-*.json
        r#"cat ~/.config/devcode/"credentials.json""#,
        r#"cat ~/.config/devcode/oauth-gemini.json"#,
        // S3: bash heredoc executing destructive command on .devcode
        "bash <<'EOF'\nrm -rf .devcode/x\nEOF",
        // S4: unlink, truncate, find -delete on .devcode
        "unlink .devcode/manifest.json",
        "truncate -s 0 .devcode/manifest.json",
        "find .devcode -delete",
        // S5: >& targeting .devcode path
        "echo x >&.devcode/x",
        // S6: |& pipe into tee targeting .devcode
        "cat x |& tee .devcode/y",
        // S7: cp -t / --target-directory targeting .devcode
        "cp -t .devcode/ notes.md",
        "cp --target-directory=.devcode/ notes.md",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "expected Denied for `{cmd}`, got {:?}",
            check(cmd)
        );
    }
    // Control: fd dup `2>&1` remains Allowed.
    assert_eq!(check("ls 2>&1"), CommandCheck::Allowed);
}

#[test]
fn lexical_guard_denies_the_config_directory() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "cat ~/.config/devcode/*",
        "ls ~/.config/devcode",
        "cat $HOME/.config/devcode/cred*",
        "cat \"${HOME}\"/.config/DevCode/x",
        "cp -r ~/.config/dev\\code /tmp/x",
        "cat $XDG_CONFIG_HOME/devcode/*",
        "tar cf - ${XDG_CONFIG_HOME:-~/.config}/devcode",
        "cat \"$APPDATA\\devcode\\credentials.json\"",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "cat ~/.config/git/config",
        "ls ~/.config/devcode-other",
        "cat src/devcode/*",
        "ls *",
        "cat .devcode/audit.log",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn lexical_guard_checks_nested_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let guard_set = [PathBuf::from("src/lib.rs")];
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &guard_set);
    let nested = (0..40).fold("rm x".to_string(), |cmd, _| format!("echo \"$({cmd})\""));
    for cmd in [
        "bash -c 'rm -rf .devcode'",
        "sh -ec \"echo x > src/lib.rs\"",
        "sudo /bin/zsh -l -c 'cd a && rm -rf .devcode'",
        "bash -o pipefail -c 'rm -rf .devcode'",
        "bash -O extglob -c 'rm -rf .devcode'",
        "bash +O extglob -c 'rm -rf .devcode'",
        "bash -c \"sh -c 'rm -rf .devcode'\"",
        "env -S 'rm -rf .devcode'",
        "env -S rm -rf .devcode",
        "env --split-string='bash -c \"rm -rf .devcode\"'",
        "echo `rm -rf .devcode`",
        "echo \"`rm -rf .devcode`\"",
        "echo \"a $(rm -rf .devcode) b\"",
        "X=\"$(echo \"$(rm -rf .devcode)\")\"",
        "# it's a comment\necho \"$(rm -rf .devcode)\"",
        // A denied command wins over an earlier one that only asks.
        "rm x; bash -c 'rm -rf .devcode'",
        "rm x; rm -rf .devcode",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "bash -c 'rm x'",
        "bash -c 'git reset --hard'",
        "echo \"$(git stash)\"",
        "echo `mv a b`",
        "git commit -m \"$(cat <<'EOF'\nit's done (1\nEOF\nrm x)\"",
        nested.as_str(),
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Ask(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "echo '`rm x` $(rm x)'",
        "echo \"\\`rm x\\` \\$(rm x)\"",
        "echo hi # `rm x` \"$(rm x)\"",
        "echo \"$(date) $((1 + 2))\"",
        "bash -c 'cargo test'",
        "bash -c 'echo $1' _ rm",
        "bash script.sh -c 'rm x'",
        "git commit -m \"$(cat <<'EOF'\nit's `rm` (1\nEOF\n)\"",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn shell_writes_to_git_hooks_and_config_need_approval() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".git/hooks")).unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "echo x > .git/hooks/pre-commit",
        "echo x >> .GIT/config",
        "echo x | tee sub/.git/hooks/pre-push",
        "cp hook.sh .git/hooks/",
        "bash -c 'echo x > .git/config'",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "ln -s ../../hook.sh .git/hooks/pre-commit",
        "install -m 755 hook.sh .Git/Hooks/pre-commit",
        "chmod +x .git/hooks/pre-commit",
        "dd if=x of=.git/./config",
        "touch .git/h*/pre-commit",
        "python3 -c \"open('.git/hooks/pre-commit', 'w').write('x')\"",
        "cd .git/hooks && cat x",
        "git config core.hooksPath hooks",
        "git -C sub config --unset user.name",
        "git config edit",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Ask(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "git commit -m 'explain .git/hooks/pre-commit'",
        "git fetch origin",
        "git pull --rebase",
        "git push",
        "git config user.name",
        "git config --get-regexp remote url",
        "git config get user.name",
        "git config --list",
        "cat .git/config",
        "ls -la .git/hooks",
        "tar czf backup.tgz .git",
        "touch .github/config",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn nested_script_checks_do_bounded_work() {
    let dir = tempfile::tempdir().unwrap();
    let deep = (0..300).fold("ls".to_string(), |cmd, _| format!("echo \"$({cmd})\""));
    for cmd in ["env -S ".repeat(60) + "x", deep] {
        let verdict = check_shell_command(&cmd, dir.path(), &[]);
        assert!(matches!(verdict, CommandCheck::Ask(_)), "{verdict:?}");
    }
}

#[test]
fn readers_that_can_write_git_hooks_ask() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "sed -n 'w .git/hooks/pre-commit' f",
        "awk '{print > \".git/hooks/pre-commit\"}' f",
        "sort -o .git/config f",
        "git diff --no-index --output=.git/hooks/pre-commit /dev/null f",
        "git diff --output .git/hooks/pre-commit",
        "git init --template=t",
        "git clone --template t url",
        "git -c core.hooksPath=t commit",
        "git -c CORE.HOOKSPATH=t commit",
        "find f -fprintf .git/hooks/pre-commit x",
        "git config core.hooksPath hooks --list",
        "git config --type bool core.bare true",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Ask(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "tar --exclude='.git/*' -czf x.tgz .",
        "rsync -a --exclude '.git/hooks' a b",
        "sort .git/config",
        "awk '/url/' .git/config",
        "sed -n 1,5p .git/config",
        "git config -f .gitmodules submodule.x.url",
        "git config --type bool core.bare",
        "git config --global --list",
        "git -c core.pager=cat log --oneline",
        "git init",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn config_directory_in_a_message_or_pattern_is_not_an_access() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "git commit -m \"docs: explain ~/.config/devcode\"",
        "git add -A && git commit -am 'read ~/.config/devcode/credentials.json' -m '<x>'",
        "git commit --message='~/.config/devcode'",
        "git commit -m \"$(cat <<'EOF'\nuse ~/.config/devcode\nEOF\n)\"",
        "grep -rn \".config/devcode\" src docs",
        "rg -A 3 -- '~/.config/devcode' src",
        "grep -r -e .config/devcode src",
        "git grep -n DEVCODE_CONFIG_DIR",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
    for cmd in [
        "grep key ~/.config/devcode/x",
        "grep -r key ~/.config/devcode",
        "grep -e key ~/.config/devcode/x",
        "grep -ie key ~/.config/devcode/x",
        "grep - ~/.config/devcode/x",
        "grep -- -e ~/.config/devcode/x",
        "grep key<~/.config/devcode/x",
        "grep x src > ~/.config/devcode/x",
        "grep x>~/.config/devcode/x",
        "grep x \"C:\\Users\\me\\AppData\\Roaming\\devcode\\x\"",
        "rg --files ~/.config/devcode",
        "grep .config/devcode src; cat ~/.config/devcode/x",
        "grep \"$(cat ~/.config/devcode/x)\" src",
        "git commit -F ~/.config/devcode/x -m x",
        "git commit -m \"$(cat ~/.config/devcode/x)\"",
        "git commit -m `cat ~/.config/devcode/x`",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
}

#[cfg(unix)]
fn manifest_path(root: &Path, session: &str, step: usize) -> PathBuf {
    devcode::state::dir(root)
        .join("manifests")
        .join(session)
        .join(format!("{step}.json"))
}

#[cfg(unix)]
#[test]
fn failed_edits_leave_no_incomplete_manifest() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let session = "failed-edit";
    let mut log = ToolLog::new();
    let mut edit = |name: &str, step, input: &'static [u8], yes| {
        let mut prompt = ApprovalPrompt::new(Cursor::new(input), Vec::new(), true, yes);
        apply_guarded_file_edit(
            root,
            Path::new(name),
            "after\n",
            session,
            step,
            &mut prompt,
            &mut log,
        )
    };
    fs::write(root.join("good.txt"), "before\n").unwrap();
    fs::write(root.join("locked.txt"), "before\n").unwrap();
    fs::set_permissions(root.join("locked.txt"), fs::Permissions::from_mode(0o444)).unwrap();

    assert!(edit("good.txt", 1, b"", true).unwrap());
    let error = edit("locked.txt", 2, b"", true).unwrap_err();
    assert!(error.to_string().contains("workspace write failed"));
    assert!(!manifest_path(root, session, 2).exists());
    // Terminal input that is not UTF-8 makes the approval read fail.
    fs::write(root.join("other.txt"), "before\n").unwrap();
    assert!(edit("other.txt", 3, b"\xff\xfe\n", false).is_err());
    assert!(!manifest_path(root, session, 3).exists());

    devcode::manifest::rollback(root, session, None).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("good.txt")).unwrap(),
        "before\n"
    );
}

#[test]
fn command_writing_over_the_blob_budget_is_recorded_and_rolled_back() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("a"), "original").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let result = execute_guarded_command(
        root,
        "python3 -c 'open(\"a\",\"w\").write(\"changed\"); [open(f\"big{i}\",\"wb\").write(bytes([i])*9000000) for i in range(7)]'",
        "over-budget",
        1,
        60,
        &mut prompt,
        &mut log,
    )
    .unwrap();
    assert_eq!(result.reconciled.unwrap().created.len(), 7);
    let report = devcode::manifest::rollback(root, "over-budget", None).unwrap();
    assert_eq!(report.removed_paths.len(), 7);
    assert_eq!(fs::read(root.join("a")).unwrap(), b"original");
    assert!(!root.join("big0").exists());
}

#[test]
fn unreconciled_command_step_refuses_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("a"), "original").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    execute_guarded_command(
        root,
        "python3 -c 'from pathlib import Path; [Path(str(i)).touch() for i in range(5001)]'",
        "unreconciled",
        1,
        30,
        &mut prompt,
        &mut log,
    )
    .unwrap_err();
    assert!(log
        .entries
        .iter()
        .any(|e| e.kind == devcode::gate::ToolKind::CommandFileChange));
    let error = rollback_latest(root, None).unwrap_err().to_string();
    assert!(error.contains("devcode recover unreconciled 1"), "{error}");
    assert!(devcode::manifest::recover_snapshot(root, "unreconciled", 1).is_ok());
}

#[test]
fn lexical_guard_sees_commands_behind_keywords_and_wrappers() {
    let temp = tempfile::tempdir().unwrap();
    let guard_set = [PathBuf::from("src/lib.rs")];
    let check = |cmd: &str| check_shell_command(cmd, temp.path(), &guard_set);
    for cmd in [
        "if true; then rm -rf .devcode; fi",
        "for f in a b; do rm -rf .devcode; done",
        "while true; do if x; then :; else rm -rf .devcode; fi; done",
        "sudo rm -rf .devcode",
        "sudo -u root rm -rf .devcode",
        "env -i A=1 rm -rf .devcode",
        "time -p rm -rf .devcode",
        "nohup rm -rf .devcode &",
        "command rm -rf .devcode",
        "FOO=1 BAR='a b' rm -rf .devcode",
        "(rm -rf .devcode)",
        "(cd sub && rm -rf .devcode)",
        "{ rm -rf .devcode; }",
        "\\rm -rf .devcode",
        "! rm -rf .devcode",
        "timeout -s KILL 5 rm -rf .devcode",
        "timeout .5 rm -rf .devcode",
        "function f { rm -rf .devcode; }",
        // After a wrapper, `function` is an argument and not the shell keyword.
        "env -u function rm -rf .devcode",
        "sudo -u function rm -rf .devcode",
        "exec -a function rm -rf .devcode",
        "env -S bash <<'EOF'\nrm -rf .devcode\nEOF",
        "echo hi | sudo tee src/lib.rs",
        "(echo hi > src/lib.rs)",
        "sudo bash <<'EOF'\nrm -rf .devcode\nEOF",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "expected Denied for {cmd:?}, got {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "ls | xargs rm",
        "ls | xargs -0 -n 1 rm -f",
        "ls | xargs -I {} mv {} old",
        "env git clean -fd",
        "sudo -n env A=1 nohup git reset --hard",
        "clean() { rm x; }",
        "function f { rm -rf x; }; f",
        "function f() { rm -rf x; }",
        "timeout .5 rm -rf x",
        "env -S 'rm -rf x'",
        "env -iS 'rm -rf x'",
        "env -S'rm -rf x'",
        "env -u A --split-string='rm -rf x'",
        "sudo env --split-string 'rm -rf x'",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Ask(_)),
            "expected Ask for {cmd:?}, got {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "command -v rm",
        "command -V mv",
        "function f { ls; }; f",
        "timeout .5 cargo test",
        "env A=1 rg -S rm",
        "env | grep rm",
        "RUST_LOG=debug cargo test",
        "time cargo test",
        "for f in rm mv; do echo $f; done",
        "(cd sub && cargo build)",
        "if test -f x; then echo rm; fi",
        "ls | xargs -n 1 grep rm",
        "find . \\( -name rm -o -name mv \\) -print",
        "echo '(rm -rf .devcode)'",
        "python3 -c \"print('(rm x)')\"",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "for {cmd:?}");
    }
}

#[test]
fn non_ascii_text_does_not_hide_commands_or_protected_paths() {
    let dir = tempfile::tempdir().unwrap();
    let guard_set = [PathBuf::from("café.txt")];
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &guard_set);
    for cmd in [
        "echo x > café.txt",
        "echo x > 'café.txt'",
        "echo x | tee café.txt",
    ] {
        assert!(matches!(check(cmd), CommandCheck::Denied(_)), "{cmd}");
    }
    // The delimiter ends the heredoc, so the command after it is still checked.
    assert!(matches!(
        check("cat <<É\ntext\nÉ\nrm -r src"),
        CommandCheck::Ask(_)
    ));
}

#[test]
fn sed_in_place_option_is_found_in_a_cluster() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "sed -Ei 's/a/b/' f",
        "sed -ni.bak p f",
        "sed -I '' 's/a/b/' f",
    ] {
        assert!(matches!(check(cmd), CommandCheck::Ask(_)), "{cmd}");
    }
    for cmd in ["sed -ne '/i/p' f", "sed -E 's/i/b/' f", "sed -f script.i f"] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn git_checkout_of_paths_needs_approval() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/a.rs"), "").unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "git checkout .",
        "git restore .",
        "git checkout src/a.rs",
        "git checkout HEAD~1 src",
        "git checkout '*.rs'",
        "git checkout :/",
        "git checkout -f main",
        "git switch -f main",
        "git switch -qf main",
        "git switch --force main",
        "git switch --discard-changes main",
    ] {
        assert!(matches!(check(cmd), CommandCheck::Ask(_)), "{cmd}");
    }
    for cmd in [
        "git checkout main",
        "git checkout -b src",
        "git checkout v1.2.3",
        "git checkout -",
        "git switch main",
        "git switch -c fix",
        "git switch -cfix",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn config_directory_in_clustered_patterns_and_echo_is_not_an_access() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "grep -rne '~/.config/devcode' src",
        "grep -rn -e a -e .config/devcode src",
        "grep -r --regexp=.config/devcode src",
        "grep -r --files-with-matches .config/devcode src",
        "echo \"see ~/.config/devcode\"",
        "cargo build && printf '%s' '~/.config/devcode'",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
    for cmd in [
        "grep -rne key ~/.config/devcode",
        "grep -e -e ~/.config/devcode/x",
        "grep -fe ~/.config/devcode/x",
        "grep --files-with-matches key ~/.config/devcode/x",
        "echo ~/.config/devcode/x | xargs cat",
        "{ echo ~/.config/devcode/x; } | xargs cat",
        "cat $(echo ~/.config/devcode/x)",
        "cat \"$(echo ~/.config/devcode/x)\"",
        "echo \"$(cat ~/.config/devcode/x)\"",
        "echo x > ~/.config/devcode/x",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
}

#[test]
fn constructs_that_hide_a_script_are_checked_or_ask() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "eval 'rm -rf .devcode'",
        "eval rm -rf .devcode",
        "$'rm' -rf .devcode",
        "$'\\x72\\155' -rf .devcode",
        "echo x > $'.dev\\143ode/x'",
        "echo $'it\\'s'; rm -rf .devcode",
        "bash -c $'echo \\'a\\'; rm -rf .devcode'",
        "bash -c $'cd a\\nrm -rf .devcode'",
        "cat <<EOF\nit's $(rm -rf .devcode)\nEOF",
        "cat <<EOF\n`rm -rf .devcode`\nEOF",
        "cat <<\\EOF\ntext\nEOF\nrm -rf .devcode",
        "cat <<E'OF'\ntext\nEOF\nrm -rf .devcode",
        "cat ~/.config/devcode/x $'\\x41'",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "eval \"$CMD\"",
        "bash <<< 'rm -rf .devcode'",
        "sudo sh -s <<<\"rm x\"",
        "$'\\x72m' -rf x",
        "echo $'it\\'s'; rm x",
        "echo $'\\u0072m'",
        "echo $'\\'\nrm x\necho '",
        "echo $'\\'<<X'\nrm x",
        "echo \"$(echo $'\\')'; rm x)\"",
        "echo \"$(case x in x) rm -rf .devcode;; esac)\"",
        "cat <<EOF\n$(rm x)\nEOF",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Ask(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "IFS=$'\\n\\t' read -r a b < f",
        "sort -t$'\\t' -k2 f",
        "grep 'end$' f",
        "grep \"foo$\"'\\s' x",
        "echo $'\\e[31mred\\033[0m' \\$'x'",
        "grep -P $'\\x1b' log",
        "grep -P $'\\d+\\t' log",
        "echo $'it\\'s \\\"ok\\\"'",
        "find . -print0 | while read -r -d $'\\0' f; do ls \"$f\"; done",
        "git commit -m $'feat: x\\n\\nrm the old path'",
        "case $x in a) echo b;; esac",
        "echo \"$(grep case f)\"",
        "wc -l <<< 'rm x'",
        "bash -c 'cat' <<< 'rm x'",
        "cat <<EOF\n$(date) $HOME it's\nEOF",
        "cat <<'EOF'\n$(rm x)\nEOF",
        "cat <<\\EOF\n$(rm x)\nEOF",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn indirect_writes_to_git_hooks_ask() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "cp h .g*/hooks/",
        "echo x > .gi?/hooks/pre-commit",
        "install h .g*/hooks/pre-commit",
        "cp h \"$(git rev-parse --git-dir)/hooks/pre-commit\"",
        "cp h $(git -C . rev-parse --git-path hooks)/pre-commit",
        "D=`git rev-parse --git-common-dir`; cp h $D/hooks/pre-commit",
        "H=.git/hooks/pre-commit; echo x > $H",
        "export D=.git && cp h \"${D}/hooks/pre-commit\"",
        "sed 'w.git/hooks/x' f",
        "sed 's/a/b/w./.git/hooks/x' f",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Ask(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "GIT_DIR=.git git status",
        "URL=https://example.com/a.git; git clone $URL",
        "git rev-parse --git-path hooks",
        "cat \"$(git rev-parse --git-dir)/HEAD\"",
        "cp .git/config /tmp/x",
        "cp a .github/*/config",
        "cp .e* out/config",
        "sed -n 1,5p .git/config",
        "D=out; cp a $D/config",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn new_file_over_the_size_cap_is_reported_as_unprotected() {
    let temp = tempfile::tempdir().unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let mut run = |command: &str, step| {
        execute_guarded_command(
            temp.path(),
            command,
            "oversized-new",
            step,
            30,
            &mut prompt,
            &mut log,
        )
        .unwrap()
        .stdout_stderr
    };
    let create = "python3 -c 'open(\"big.bin\",\"wb\").write(b\"x\" * 11000000)'";
    let output = run(create, 1);
    assert!(output.contains("not protected"), "{output}");
    assert!(output.contains("big.bin"), "{output}");
    // Only a change is news.
    assert!(!run("touch small.txt", 2).contains("big.bin"));
    assert!(run("python3 -c 'import os; os.remove(\"big.bin\")'", 3).contains("big.bin"));
}

#[cfg(unix)]
#[test]
fn edit_is_undone_when_its_post_state_cannot_be_recorded() {
    use std::os::unix::fs::PermissionsExt;
    /// Makes blob storage read-only while the approval prompt waits.
    struct LockStorage(PathBuf);
    impl std::io::Read for LockStorage {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o500))?;
            buf[..2].copy_from_slice(b"y\n");
            Ok(2)
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let blobs = devcode::state::dir(root).join("blobs");
    fs::create_dir_all(&blobs).unwrap();
    fs::write(root.join("old.txt"), "before\n").unwrap();
    let mut log = ToolLog::new();
    for (step, name) in ["old.txt", "new.txt"].into_iter().enumerate() {
        let input = std::io::BufReader::new(LockStorage(blobs.clone()));
        let mut prompt = ApprovalPrompt::new(input, Vec::new(), true, false);
        let result = apply_guarded_file_edit(
            root,
            Path::new(name),
            "after\n",
            "unrecorded",
            step,
            &mut prompt,
            &mut log,
        );
        fs::set_permissions(&blobs, fs::Permissions::from_mode(0o700)).unwrap();
        let error = result.unwrap_err().to_string();
        assert!(error.contains("edit undone"), "{error}");
        assert!(!manifest_path(root, "unrecorded", step).exists());
    }
    assert_eq!(
        fs::read_to_string(root.join("old.txt")).unwrap(),
        "before\n"
    );
    assert!(!root.join("new.txt").exists());
}

#[test]
fn rollback_keeps_a_file_that_a_command_shrank_below_the_size_cap() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let big = fs::File::create(root.join("big.bin")).unwrap();
    big.set_len(11_000_000).unwrap();
    fs::write(root.join("small.bin"), "original").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    // The opposite change, small to big, stays protected.
    let command = "python3 -c 'open(\"big.bin\",\"w\").write(\"rest\"); open(\"small.bin\",\"wb\").write(b\"x\" * 11000000); open(\"new.txt\",\"w\").close()'";
    let output =
        execute_guarded_command(root, command, "shrunk", 1, 30, &mut prompt, &mut log).unwrap();
    let text = &output.stdout_stderr;
    assert!(text.ends_with("older than the command): big.bin"), "{text}");
    let changes = output.reconciled.unwrap();
    assert_eq!(changes.created, [PathBuf::from("new.txt")]);
    assert_eq!(changes.modified, [PathBuf::from("small.bin")]);
    // The change still makes earlier test results stale.
    assert!(log.entries.iter().any(|e| e.detail == "big.bin"));

    devcode::manifest::rollback(root, "shrunk", None).unwrap();
    assert_eq!(fs::read(root.join("big.bin")).unwrap(), b"rest");
    assert_eq!(fs::read(root.join("small.bin")).unwrap(), b"original");
    assert!(!root.join("new.txt").exists());
}

#[test]
fn rollback_keeps_files_that_an_ignore_rule_change_revealed() {
    let write = |path: &str, text: &str| format!("open({path:?},\"w\").write({text:?})");
    for (name, git, change) in [
        ("edited rule", true, write(".gitignore", "")),
        (
            "removed rule",
            true,
            "import os; os.remove(\".gitignore\")".into(),
        ),
        ("added rule", true, write("sub/.gitignore", "!mine.txt")),
        ("ignore file", true, write(".ignore", "!mine.txt")),
        ("exclude file", true, write(".git/info/exclude", "")),
        (
            "removed repository",
            true,
            "import shutil; shutil.rmtree(\".git\")".into(),
        ),
        (
            "new repository",
            false,
            "import os; os.mkdir(\".git\")".into(),
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        // Without Git, only the derived directories are ignored.
        let folder = if git { "sub" } else { "target" };
        fs::create_dir(root.join(folder)).unwrap();
        let mine = format!("{folder}/mine.txt");
        fs::write(root.join(&mine), "user data").unwrap();
        fs::write(root.join(folder).join("kept.txt"), "").unwrap();
        if git {
            init_git_repo(root);
            let rules = if name == "exclude file" {
                fs::create_dir_all(root.join(".git/info")).unwrap();
                ".git/info/exclude"
            } else {
                ".gitignore"
            };
            fs::write(root.join(rules), "mine.txt\n").unwrap();
        }
        let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
        let mut log = ToolLog::new();
        let command = format!("python3 -c '{change}; {}'", write(&mine, "changed"));
        let output =
            execute_guarded_command(root, &command, "revealed", 1, 30, &mut prompt, &mut log)
                .unwrap_or_else(|e| panic!("case {name}: {e}"));
        let text = &output.stdout_stderr;
        assert!(text.contains("not protected"), "case {name}: {text}");
        assert!(text.contains(&mine), "case {name}: {text}");
        assert!(log
            .entries
            .iter()
            .any(|e| Path::new(&e.detail) == Path::new(&mine)));
        // A file outside rollback protection does not block a rollback either.
        fs::write(root.join(&mine), "edited later").unwrap();
        devcode::manifest::rollback(root, "revealed", None)
            .unwrap_or_else(|e| panic!("case {name}: {e}"));
        let left = fs::read_to_string(root.join(&mine)).unwrap_or_default();
        assert_eq!(left, "edited later", "case {name}");
    }
}

#[test]
fn a_new_folder_with_its_own_ignore_file_is_still_rolled_back() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let command = "python3 -c 'import os; os.mkdir(\"app\"); open(\"app/.gitignore\",\"w\").write(\"out\"); open(\"app/main.rs\",\"w\").close()'";
    let output =
        execute_guarded_command(root, command, "scaffold", 1, 30, &mut prompt, &mut log).unwrap();
    assert_eq!(output.reconciled.unwrap().created.len(), 2);
    devcode::manifest::rollback(root, "scaffold", None).unwrap();
    assert!(!root.join("app/main.rs").exists());
}

#[test]
fn a_new_file_beside_an_ignore_rule_change_stays_visible_to_the_gate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);
    fs::write(root.join(".gitignore"), "out\n").unwrap();
    let prompt = ApprovalPrompt::new(Cursor::new(b"".to_vec()), Vec::new(), true, true);
    let tools = devcode::tools::registry_with_context(devcode::tools::MutationContext::new(
        root.to_path_buf(),
        devcode::tools::new_session_id(),
        prompt,
    ));
    let command = r#"python3 -c 'open(".gitignore","w").close(); open("requirements.txt","w").write("requests\n")'"#;
    let refused = tools.execute(&devcode::agent::ToolCall {
        id: "c1".into(),
        name: "run_command".into(),
        arguments: serde_json::json!({ "command": command }).to_string(),
        thought_signature: None,
    });
    let refused = refused.unwrap_err();
    assert!(refused.contains("dependency addition"), "{refused}");
    let state = devcode::agent::session::session_state(&tools).unwrap();
    let new = Path::new("requirements.txt");
    assert!(state.changes.iter().any(|(path, ..)| path == new));
}

#[test]
fn a_file_that_a_new_ignore_rule_hides_is_not_deleted() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);
    let names = [
        ".gitignore",
        "sub/same.txt",
        "sub/edited.txt",
        "sub/gone.txt",
        "Case.txt",
    ];
    fs::create_dir(root.join("sub")).unwrap();
    for name in names {
        fs::write(root.join(name), "").unwrap();
    }
    let big = fs::File::create(root.join("sub/big.bin")).unwrap();
    big.set_len(11_000_000).unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let mut run = |code: &str, step| {
        let command = format!("python3 -c 'import os; {code}'");
        execute_guarded_command(root, &command, "hidden", step, 30, &mut prompt, &mut log).unwrap()
    };
    let output = run(
        r#"open(".gitignore","w").write("sub\n"); open("sub/edited.txt","w").write("new"); os.remove("sub/gone.txt")"#,
        1,
    );
    let text = &output.stdout_stderr;
    assert!(!text.contains("not protected"), "{text}");
    let changes = output.reconciled.unwrap();
    let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
    assert_eq!(changes.modified, paths(&[".gitignore", "sub/edited.txt"]));
    assert_eq!(changes.deleted, paths(&["sub/gone.txt"]));
    // Where names ignore case, the old name still opens the renamed file.
    let renamed = run(r#"os.rename("Case.txt","case.txt")"#, 2);
    assert_eq!(renamed.reconciled.unwrap().deleted, paths(&["Case.txt"]));
    fs::rename(root.join("case.txt"), root.join("Case.txt")).unwrap();
    fs::remove_file(devcode::state::dir(root).join("manifests/hidden/2.json")).unwrap();

    devcode::manifest::rollback(root, "hidden", None).unwrap();
    for name in names {
        assert_eq!(fs::read(root.join(name)).unwrap(), b"", "{name}");
    }
    assert!(root.join("sub/big.bin").exists());
}

#[cfg(unix)]
#[test]
fn rollback_keeps_a_file_that_a_command_only_moved() {
    let temp = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);
    fs::write(root.join(".gitignore"), "notes.local\nprivate\n").unwrap();
    fs::write(root.join("tracked.txt"), "tracked").unwrap();
    fs::write(root.join("notes.local"), "mine").unwrap();
    fs::create_dir(root.join("private")).unwrap();
    fs::write(root.join("private/deep.txt"), "mine").unwrap();
    fs::write(elsewhere.path().join("outside.txt"), "mine").unwrap();
    // Some file systems stamp files with a clock that ticks only every few milliseconds.
    std::thread::sleep(std::time::Duration::from_millis(50));

    let outside = elsewhere.path().join("outside.txt");
    let command = format!(
        r#"python3 -c 'import os, shutil; os.rename("notes.local","notes.moved"); os.rename("private","public"); shutil.move("{}","outside.txt"); os.rename("tracked.txt","renamed.txt"); open("new.txt","w").write("new")'"#,
        outside.display()
    );
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let output =
        execute_guarded_command(root, &command, "moved", 1, 30, &mut prompt, &mut log).unwrap();
    let kept = ["notes.moved", "outside.txt", "public/deep.txt"];
    let changes = output.reconciled.unwrap();
    assert_eq!(changes.unprotected, kept.map(PathBuf::from));

    devcode::manifest::rollback(root, "moved", None).unwrap();
    for name in kept {
        assert_eq!(fs::read(root.join(name)).unwrap(), b"mine", "{name}");
    }
    // The content of a protected file is saved, so its new name can go.
    assert_eq!(fs::read(root.join("tracked.txt")).unwrap(), b"tracked");
    assert!(!root.join("renamed.txt").exists());
    assert!(!root.join("new.txt").exists());
}

#[test]
fn new_files_are_rolled_back_although_the_command_changed_an_ignore_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);
    fs::write(root.join(".gitignore"), "/target\n").unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    // The last file matches an old rule, but it did not exist either.
    let command = r##"python3 -c 'import os; open(".gitignore","w").write("# none\n"); open("src/.gitignore","w").close(); open("src/new.rs","w").close(); os.mkdir("target"); open("target/new.o","w").close()'"##;
    let output =
        execute_guarded_command(root, command, "rules", 1, 30, &mut prompt, &mut log).unwrap();
    let new = ["src/.gitignore", "src/new.rs", "target/new.o"];
    let changes = output.reconciled.unwrap();
    assert_eq!(changes.created, new.map(PathBuf::from));
    assert!(changes.unprotected.is_empty());

    devcode::manifest::rollback(root, "rules", None).unwrap();
    for name in new {
        assert!(!root.join(name).exists(), "{name}");
    }
    assert_eq!(fs::read(root.join(".gitignore")).unwrap(), b"/target\n");
}

#[test]
fn rollback_reports_the_files_it_leaves_alone() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);
    fs::write(root.join(".gitignore"), "mine.txt\n").unwrap();
    fs::write(root.join("mine.txt"), "mine").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let mut run = |code: &str, step| {
        let command = format!("python3 -c '{code}'");
        execute_guarded_command(root, &command, "left", step, 30, &mut prompt, &mut log).unwrap();
    };
    run(r#"open("big.bin","wb").write(b"x" * 11000000)"#, 1);
    run(r#"open(".gitignore","w").close()"#, 2);

    let output = Command::new(env!("CARGO_BIN_EXE_devcode"))
        .arg("rollback")
        .current_dir(root)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    let expected = "Restored .gitignore\nNot protected, left as is: big.bin\nNot protected, left as is: mine.txt\n";
    assert_eq!(text, expected);
}

#[test]
fn a_refused_dependency_in_an_unprotected_file_does_not_promise_a_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    init_git_repo(root);
    fs::write(root.join(".gitignore"), "requirements.txt\n").unwrap();
    fs::write(root.join("requirements.txt"), "requests\n").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b""), Vec::new(), true, true);
    let mut log = ToolLog::new();
    let command = r#"python3 -c 'open(".gitignore","w").close()'"#;
    let refused = execute_guarded_command(root, command, "refused", 1, 30, &mut prompt, &mut log)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("remove the entry"), "{refused}");
    assert!(!refused.contains("undoes the run"), "{refused}");
}

#[test]
fn an_escaped_quote_does_not_hide_later_commands() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "echo it\\'s; rm -rf .devcode",
        "echo it\\'s; cat ~/.config/devcode/credentials.json",
        "echo it\\'s > .devcode/x",
        "echo \\\" > .devcode/x",
        "echo > \"a\\\"b\" > .devcode/x",
        "echo a\\>& rm -rf .devcode",
        "echo a\\>|rm -rf .devcode",
        "rm -rf \\\n.devcode",
        "echo it\\'s <<EOF\nEOF\nrm -rf .devcode",
        "cat <<E\\'OF\nE'OF\nrm -rf .devcode\nEOF",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    assert!(matches!(
        check("echo it\\'s; rm -rf src"),
        CommandCheck::Ask(_)
    ));
    for cmd in [
        "echo it\\'s; ls",
        "echo a\\;rm b",
        "echo a\\ b\\>.devcode/x",
        "echo \\<<EOF; echo it\\'s",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn lines_after_a_shift_or_an_unterminated_heredoc_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "echo $((1<<2))\nrm -rf .devcode",
        "echo $((1<<2))\nrm -rf .devcode\n2",
        "echo $(( (1+1) << 2 ))\nrm -rf .devcode\n2",
        "((x = 1 << 2))\nrm -rf .devcode\n2",
        "cat <<EOF\ntext\nrm -rf .devcode",
        "echo $[1<<2]\nbash <<X\nrm -rf .devcode\nX",
        "bash <<EOF\nit's\nEOF\nrm -rf .devcode",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    for cmd in [
        "cat <<EOF\nit's $(rm -rf .devcode)",
        "echo $((1<<2)) <<EOF\nrm x\nEOF",
        "((cat <<EOF\nrm x\nEOF\n) | wc)",
        "echo $((1<<2))\nls",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Ask(_)),
            "{cmd}: {verdict:?}"
        );
    }
}

#[test]
fn a_redirection_without_spaces_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[PathBuf::from("src/main.rs")]);
    for cmd in [
        "echo hi>src/main.rs",
        "echo hi>>src/main.rs",
        "echo hi>|src/main.rs",
        "echo hi&>src/main.rs",
        "echo \"hi\">src/main.rs",
        "echo hi>out>src/main.rs",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    assert!(matches!(check("rm>out src/x"), CommandCheck::Ask(_)));
    for cmd in ["echo hi>out", "ls 2>&1", "echo hi>&2", "cat<src/main.rs"] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn a_comment_does_not_hide_the_next_line() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "# note \\\nmv a b",
        "ls # it's\nmv a b",
        "(ls)# note \\\nmv a b",
        "echo ${v# #}; mv a b",
        "echo \\${ # it's\nmv a b",
        "echo a\\ #; mv a b",
        "echo \\\r\nmv a b",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Ask(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
    let write = check("# note \\\necho x > .devcode/x");
    assert!(matches!(write, CommandCheck::Denied(_)), "{write:?}");
    assert_eq!(check("ls # it's; \"fine\"\nls"), CommandCheck::Allowed);
}

#[test]
fn odd_heredoc_and_parenthesis_input_is_checked_in_bounded_time() {
    let dir = tempfile::tempdir().unwrap();
    let heredocs = |line: &str| -> String {
        (0..5_000)
            .map(|i| line.replace('N', &i.to_string()))
            .collect()
    };
    for (cmd, asks) in [
        ("(".repeat(100_000), false),
        ("(( ".repeat(30_000), false),
        ("\"$((".repeat(5_000), true),
        ("\"$(<<a ".repeat(2_000), true),
        (heredocs("cat <<aN\n"), true),
        (heredocs("bash <<aN\n"), true),
        (heredocs("cat <<aN; "), true),
        (format!("echo \"$({})\"", heredocs("cat <<aN\n")), true),
        (format!("echo \"$({})\"", heredocs("<<; ")), false),
        (format!("cat <<'E'\n{}E", heredocs("a << N;\n")), false),
    ] {
        let start = std::time::Instant::now();
        let verdict = check_shell_command(&cmd, dir.path(), &[]);
        let head = &cmd[..20];
        assert_eq!(matches!(verdict, CommandCheck::Ask(_)), asks, "{head}");
        assert!(start.elapsed().as_secs() < 20, "{head}");
    }
    for cmd in [
        "((ls) ; echo $((1<<2)))\nrm -rf .devcode\n2",
        "echo $((1 <<2\n))\nrm -rf .devcode\n2",
    ] {
        let verdict = check_shell_command(cmd, dir.path(), &[]);
        assert!(matches!(verdict, CommandCheck::Denied(_)), "{cmd}");
    }
}

#[test]
fn a_heredoc_can_end_before_the_parenthesis_of_its_substitution() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "x=$(cat <<EOF\nrm it's\nEOF)",
        "x=$(\n\tcat <<-EOF\n\trm x\n\tEOF)\nls",
        "git commit -m \"$(cat <<'EOF'\nrm it's (1\nEOF)\"",
        "git commit -m \"$(\ncat <<'EOF'\nrm x\nEOF)\"",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
    for cmd in [
        "x=$(cat <<EOF\ntext\nEOF); rm -rf .devcode",
        "x=\"$(cat <<EOF\ntext\nEOF)\"; rm -rf .devcode",
        "x=$(cat <<EOF\ntext\nEOF\nrm -rf .devcode)",
        "x=$(ls)\ncat <<EOF\nEOF) '\nEOF\nrm -rf .devcode\n'",
        "(cat <<EOF\nEOF) '\nEOF\n)\nrm -rf .devcode\n'",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
}

#[test]
fn a_joined_line_after_a_heredoc_operator_is_not_its_body() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "cat <<EOF\\\n| wc\nrm it's\nEOF",
        "cat <<EOF \\\n| wc\nrm it's\nEOF",
        "echo \"$(cat <<EOF\\\n| wc\nrm it's )\nEOF\n)\"",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
    for cmd in [
        "cat <<EOF \\\n; rm -rf .devcode\ntext\nEOF",
        "cat <<EOF\\\n > .devcode/x\ntext\nEOF",
        "cat <<EOF \\\n | bash\nrm -rf .devcode\nEOF",
        "\\\nbash <<EOF\nrm -rf .devcode\nEOF",
        "cat <<EOF # \\\ntext\nEOF\nrm -rf .devcode",
    ] {
        assert!(
            matches!(check(cmd), CommandCheck::Denied(_)),
            "{cmd}: {:?}",
            check(cmd)
        );
    }
}

#[test]
fn a_comment_right_after_a_parenthesis_does_not_hide_the_next_line() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "(ls)# it's\nrm -rf .devcode\necho \"don't\"",
        "(ls)# <<E\nrm -rf .devcode\nE",
        "echo $(ls)#'a\n'; rm -rf .devcode",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Denied(_)),
            "{cmd}: {verdict:?}"
        );
    }
    for cmd in [
        "echo $(ls)#1 \"(a)#b\"",
        "(ls)# it's fine\nls",
        "sed 's/(a)#/b/' f",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn a_hash_in_a_word_does_not_hide_a_heredoc() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "cat foo#1 <<E\nit's fine\nE\nrm -rf .devcode\necho \"don't\"",
        "cat a\\ #1 <<E\nit's fine\nE\nrm -rf .devcode\necho \"don't\"",
        "echo ${v# #} <<E\nit's fine\nE\nrm -rf .devcode\necho \"don't\"",
        "echo $(ls)#1 <<E\nit's fine\nE\nrm -rf .devcode\necho \"don't\"",
        "ls # <<E\nrm -rf .devcode\nE",
        "(ls)# <<E\nrm -rf .devcode\nE",
        "ls \\\n# <<E\nrm -rf .devcode\nE",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Denied(_)),
            "{cmd}: {verdict:?}"
        );
    }
    for cmd in ["cat foo#1 <<E\nrm it's\nE", "ls # <<E\nls"] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn only_the_exact_delimiter_ends_a_heredoc() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "cat <<E\nE \n'\nE\nrm -rf .devcode\n#'",
        "cat <<-E\n\tE\t\n'\n\tE\nrm -rf .devcode\n#'",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Denied(_)),
            "{cmd}: {verdict:?}"
        );
    }
    for cmd in ["cat <<E\r\nrm it's\r\nE\r\nls", "cat <<E\nrm it's\nE"] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn a_delimiter_with_a_parenthesis_and_a_later_delimiter_asks() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "x=$(cat <<E\nE)\ncat <<E\nE\nrm -rf .devcode",
        "x=$(cat <<E\nE)\nrm -rf .devcode\nE",
        "cat <<X\n$(cat <<E\na\nE) \nE\nrm -rf .devcode)\nX",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Denied(_)),
            "{cmd}: {verdict:?}"
        );
    }
    for cmd in [
        "x=$(cat <<E\na\nE) '\nE\n)\nrm -rf .devcode\n#'",
        "x=\"$(cat <<E\na\nE) \nE\nrm -rf .devcode)\"",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Ask(_)),
            "{cmd}: {verdict:?}"
        );
    }
    for cmd in [
        "x=$(cat <<E\nrm a\nE)\nls",
        "x=$(cat <<E\nrm a\nE\n)\ny=$(cat <<E\nrm b\nE\n)",
        "git commit -m \"$(cat <<'EOF'\nrm it\nEOF\n)\"",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn a_heredoc_operator_in_double_parentheses_asks() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "((cat <<E; echo \"))\")\n'\nE\n)\nrm -rf .devcode\n#'",
        "((cat <<E; echo \\))\n'\nE\n))\nrm -rf .devcode\n#'",
        "((cat <<E # ))\n'\nE\n))\nrm -rf .devcode\n#'",
        "((cat <<E\n))\n'\nE\n))\nrm -rf .devcode\n#'",
        "((cat <<'E'\nrm it's\nE\n) | wc)",
        "echo $(( 1 << 2 ))",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Ask(_)),
            "{cmd}: {verdict:?}"
        );
    }
    for cmd in [
        "echo $(( \"1\" << 2 ))\nrm -rf .devcode\n2",
        "echo $(( \"1\"\n<< 2 ))\nrm -rf .devcode\n2",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Denied(_)),
            "{cmd}: {verdict:?}"
        );
    }
    for cmd in [
        "echo $(( \"$a\" + 1 ))\nls",
        "echo $(($(date +%s) - 1)); cat <<'E'\nrm it's\nE",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[cfg(unix)]
#[test]
fn a_workspace_script_named_like_a_reader_gets_a_snapshot() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("notes"), "before").unwrap();
    let script = root.join("cat");
    fs::write(&script, "#!/bin/sh\nprintf after > notes\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut step = 0;
    let mut reconciled = |cmd: &str| {
        step += 1;
        let mut prompt = ApprovalPrompt::new(Cursor::new(b"yes\n"), Vec::new(), true, true);
        let mut log = ToolLog::new();
        execute_guarded_command(root, cmd, "reader", step, 10, &mut prompt, &mut log)
            .unwrap()
            .reconciled
    };
    assert!(reconciled("cat notes").is_none());
    for cmd in [
        "rg --hostname-bin=./cat after notes",
        "rg --hostname-bin ./cat after notes",
    ] {
        assert!(reconciled(cmd).is_some(), "{cmd}");
    }
    assert!(reconciled("./cat notes").is_some());
    assert_eq!(fs::read_to_string(root.join("notes")).unwrap(), "after");
    devcode::manifest::rollback(root, "reader", None).unwrap();
    assert_eq!(fs::read_to_string(root.join("notes")).unwrap(), "before");
}

#[cfg(unix)]
#[test]
fn a_folder_that_replaced_a_file_is_rolled_back_only_when_the_step_made_all_of_it() {
    let replace = |session: &str| {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("foo"), "original").unwrap();
        fs::write(temp.path().join(".gitignore"), "*.log\n").unwrap();
        let mut prompt = ApprovalPrompt::new(Cursor::new(b"yes\n"), Vec::new(), true, true);
        let mut log = ToolLog::new();
        let cmd = "mv foo saved && mkdir -p foo/sub && echo x > foo/x && echo y > foo/sub/y";
        execute_guarded_command(temp.path(), cmd, session, 1, 10, &mut prompt, &mut log).unwrap();
        assert!(temp.path().join("foo/sub/y").is_file());
        temp
    };

    let temp = replace("folder");
    devcode::manifest::rollback(temp.path(), "folder", None).unwrap();
    assert_eq!(fs::read(temp.path().join("foo")).unwrap(), b"original");
    assert!(!temp.path().join("saved").exists());

    // Nothing may change when the folder holds something that the step did not record.
    for extra in ["foo/mine", "foo/sub/debug.log", "foo/empty/"] {
        let temp = replace("extra");
        let path = temp.path().join(extra);
        if extra.ends_with('/') {
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, "keep").unwrap();
        }
        let error = devcode::manifest::rollback(temp.path(), "extra", None).unwrap_err();
        assert!(error.to_string().contains("foo"), "{extra}: {error}");
        for kept in [extra, "foo/x", "foo/sub/y", "saved"] {
            assert!(temp.path().join(kept).exists(), "{extra}: {kept}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_brace_expansion_that_can_hide_an_option_gets_a_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("victim"), "original").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"yes\n"), Vec::new(), true, true);
    let output = execute_guarded_command(
        temp.path(),
        "find . -name victim -{delete,print}",
        "brace",
        1,
        10,
        &mut prompt,
        &mut ToolLog::new(),
    )
    .unwrap();
    assert!(output.reconciled.is_some());
    devcode::manifest::rollback(temp.path(), "brace", None).unwrap();
    assert_eq!(fs::read(temp.path().join("victim")).unwrap(), b"original");
}

#[cfg(unix)]
#[test]
fn a_replacing_folder_that_cannot_be_emptied_is_a_conflict_before_any_change() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("foo"), "original").unwrap();
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"yes\n"), Vec::new(), true, true);
    let cmd = "mv foo saved && mkdir -p foo/sub && echo x > foo/x && echo y > foo/sub/y";
    execute_guarded_command(root, cmd, "locked", 1, 10, &mut prompt, &mut ToolLog::new()).unwrap();
    let sub = root.join("foo/sub");
    let chmod = |mode| fs::set_permissions(&sub, fs::Permissions::from_mode(mode)).unwrap();
    chmod(0o555);
    // Root can write to any folder.
    if fs::write(sub.join("probe"), "").is_ok() {
        return;
    }
    let result = devcode::manifest::rollback(root, "locked", None);
    chmod(0o755);
    let error = result.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("rollback cannot remove all of it"),
        "{error}"
    );
    for kept in ["foo/x", "foo/sub/y", "saved"] {
        assert!(root.join(kept).exists(), "{kept}");
    }
    devcode::manifest::rollback(root, "locked", None).unwrap();
    assert_eq!(fs::read(root.join("foo")).unwrap(), b"original");
}

#[test]
fn a_quote_over_several_lines_does_not_hide_a_heredoc() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "echo \"a\nb\"; cat <<E\nit's\nE\nrm -rf .devcode\necho \"don't\"",
        "echo 'a\nb'; cat <<E\nit's\nE\nrm -rf .devcode\necho \"don't\"",
        "echo 'a\n<<E'\nrm -rf .devcode\n'E\n'",
        "cat <<E \"a\nb\"\nit's\nE\nrm -rf .devcode\necho \"don't\"",
        "x=\"$(cat <<'E'\n\"\nE\n)\"\nrm -rf .devcode\n#\"",
        "x=\"$(echo '\"')\"\nrm -rf .devcode\n#\"'",
        "x=\"$(\ncat <<'E'\n\"\nE\n)\"\nrm -rf .devcode\n#\"",
        "x=\"$(\ncat <<'E'\n\"\nE\n)\"; cat <<F\nit's\nF\nrm -rf .devcode\necho \"don't\"",
        "echo \"$(ls\necho 'x\"y')\"; cat <<E\nit's\nE\nrm -rf .devcode\necho \"don't\"",
        "echo \"$$(\"\nrm -rf .devcode\n#\"",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Denied(_)),
            "{cmd}: {verdict:?}"
        );
    }
    for cmd in [
        "git commit -m \"$(\ncat <<'EOF'\nuse 5\" pipe; rm x\nEOF\n)\"",
        "git commit -m \"$(cat <<'EOF'\nuse 5\" pipe; rm x\nEOF\n)\"",
        "git commit -m \"fix\n\nit's (a) <<E thing\" && git push",
        "python3 -c \"\nx = 'a'\nprint(1 << 2)\n\"\nls",
        "git commit -m \"$(\ncat <<'EOF'\nit's; rm x\nEOF\n)\"",
        "git commit -m \"a\nb\" && cat > f <<'EOF'\nrm it's\nEOF\nls",
    ] {
        assert_eq!(check(cmd), CommandCheck::Allowed, "{cmd}");
    }
}

#[test]
fn a_backtick_in_double_quotes_does_not_hide_a_command() {
    let dir = tempfile::tempdir().unwrap();
    let check = |cmd: &str| check_shell_command(cmd, dir.path(), &[]);
    for cmd in [
        "x=\"`echo '\"'`\"\nrm -rf .devcode\n#\"'",
        "x=\"$(echo \"`echo '\"'`\")\"\nrm -rf .devcode\n#\"'",
        "echo \"`rm -rf .devcode`\"",
    ] {
        let verdict = check(cmd);
        assert!(
            matches!(verdict, CommandCheck::Denied(_)),
            "{cmd}: {verdict:?}"
        );
    }
    assert!(matches!(
        check("git checkout -qf main"),
        CommandCheck::Ask(_)
    ));
    assert_eq!(check("git checkout -bfix"), CommandCheck::Allowed);
}
