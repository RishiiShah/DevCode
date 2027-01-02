#![cfg(windows)]

use devcode::approval::{check_shell_command, CommandCheck};
use std::fs::{self, OpenOptions};
use std::process::Command;

#[test]
fn native_ntfs_replace_lock_and_long_paths() {
    let root = tempfile::tempdir().unwrap();
    let mut dir = root.path().to_path_buf();
    for _ in 0..8 {
        dir.push("long-path-component-0123456789abcdef");
    }
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("unicode-λ.txt");
    fs::write(&file, b"old").unwrap();
    let replacement = dir.join("replacement");
    fs::write(&replacement, b"new").unwrap();
    fs::rename(&replacement, &file).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"new");
    let first = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&file)
        .unwrap();
    let second = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&file)
        .unwrap();
    first.lock().unwrap();
    assert!(matches!(
        second.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
}

#[test]
fn native_powershell_requires_approval_and_preserves_unicode() {
    for cmd in [
        "powershell.exe -NoProfile -Command 'Remove-Item x'",
        "pwsh -Command 'Write-Output x'",
    ] {
        assert!(matches!(
            check_shell_command(cmd, std::path::Path::new("."), &[]),
            CommandCheck::Ask(_)
        ));
    }
    let output = Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command",
        "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); Write-Output 'λ path with spaces'"]).output().unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8(output.stdout)
        .unwrap()
        .contains("λ path with spaces"));
}

#[test]
fn native_credential_manager_uses_disposable_entry() {
    let account = format!(
        "h13-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    );
    let entry = keyring::Entry::new("devcode-h13-test", &account).unwrap();
    entry.set_password("test-only").unwrap();
    let result = entry.get_password();
    entry.delete_credential().unwrap();
    assert_eq!(result.unwrap(), "test-only");
}

#[test]
fn native_junction_cannot_escape_workspace() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("file.txt"), b"original").unwrap();
    let junction = root.path().join("junction");
    let status = Command::new("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(outside.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert!(devcode::guard::check_write_path(
        root.path(),
        std::path::Path::new("junction/file.txt")
    )
    .is_err());
    fs::remove_dir(junction).unwrap();
    assert_eq!(
        fs::read(outside.path().join("file.txt")).unwrap(),
        b"original"
    );
}

#[test]
fn native_timeout_terminates_child_tree() {
    let root = tempfile::tempdir().unwrap();
    let script = "$p=Start-Process powershell.exe -ArgumentList '-NoProfile','-NonInteractive','-Command','Start-Sleep 30' -PassThru; Write-Output ('PID=' + $p.Id); Start-Sleep 30";
    let result = devcode::guard::run_bounded(
        &[
            "powershell.exe",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ],
        root.path(),
        // PowerShell can need more than three seconds to start on a busy CI runner.
        std::time::Duration::from_secs(15),
        4096,
    )
    .unwrap();
    assert!(result.timed_out);
    let output = result.output_text();
    let pid = output
        .lines()
        .find_map(|line| line.trim().strip_prefix("PID="))
        .unwrap()
        .parse::<u32>()
        .unwrap();
    let check = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!(
            "if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ exit 1 }}; exit 0"
        ))
        .status()
        .unwrap();
    assert!(check.success(), "child process {pid} survived timeout");
}

#[test]
#[ignore = "requires an explicitly supplied writable UNC test directory"]
fn native_unc_workspace() {
    let base = std::path::PathBuf::from(
        std::env::var_os("DEVCODE_H13_UNC_ROOT").expect("UNC root required"),
    );
    assert!(base.to_string_lossy().starts_with(r"\\"));
    let dir = tempfile::tempdir_in(base).unwrap();
    let path = dir.path().join("file.txt");
    fs::write(&path, b"unc").unwrap();
    assert_eq!(
        devcode::guard::canonicalize(dir.path(), std::path::Path::new("file.txt")).unwrap(),
        path.canonicalize().unwrap()
    );
}
