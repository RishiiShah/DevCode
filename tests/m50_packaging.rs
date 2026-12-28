use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn packaging_shell_scripts_pass_syntax_check() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for script in [
        "install.sh",
        "packaging/prepare-release.sh",
        "packaging/test-installer.sh",
        "packaging/test-linux-keyring.sh",
        "packaging/local-candidate.sh",
        "packaging/license-inventory.sh",
        "packaging/test-release-candidate.sh",
    ] {
        let status = Command::new("sh")
            .arg("-n")
            .arg(root.join(script))
            .status()
            .expect("sh syntax check");
        assert!(status.success(), "{script}");
    }
}

#[test]
fn prepare_release_generates_checksums_and_pins_public_key_and_rejects_bad_inputs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let prepare = |key: &str, dir: &Path| {
        let pub_file = dir.join("test.pub");
        fs::write(
            &pub_file,
            format!("untrusted comment: minisign public key\n{key}\n"),
        )
        .unwrap();
        Command::new("sh")
            .arg(root.join("packaging/prepare-release.sh"))
            .arg(&pub_file)
            .arg("v0.1.0-beta.3")
            .env(
                "DEVCODE_RELEASE_KEY_SHA256",
                format!("{:x}", Sha256::digest(key.as_bytes())),
            )
            .current_dir(dir)
            .output()
            .unwrap()
    };
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path();
    let key = "RWR0ZXN0cHVibGlja2V5MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2";
    assert!(!prepare(key, work).status.success());

    for target in ["aarch64-apple-darwin", "aarch64-unknown-linux-gnu"] {
        fs::write(work.join(format!("devcode-{target}.tar.gz")), b"archive").unwrap();
    }
    assert!(!prepare("RWshort", work).status.success());
    let invalid_tag = Command::new("sh")
        .arg(root.join("packaging/prepare-release.sh"))
        .arg(work.join("test.pub"))
        .arg("../v0.1.0-beta.3")
        .current_dir(work)
        .output()
        .unwrap();
    assert!(!invalid_tag.status.success());
    let wrong_version = Command::new("sh")
        .arg(root.join("packaging/prepare-release.sh"))
        .arg(work.join("test.pub"))
        .arg("v0.1.0")
        .current_dir(work)
        .output()
        .unwrap();
    assert!(!wrong_version.status.success());
    assert!(!work.join("SHA256SUMS").exists());
    let ok = prepare(key, work);
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let sums = fs::read_to_string(work.join("SHA256SUMS")).unwrap();
    assert_eq!(sums.lines().count(), 3, "{sums}");
    assert_eq!(sums.lines().next(), Some("# devcode-release v0.1.0-beta.3"));
    let installer = fs::read_to_string(work.join("install.sh")).unwrap();
    assert!(installer.contains(key));
    assert!(!installer.contains("@MINISIGN_PUBLIC_KEY@"));
    assert!(installer.contains("VERSION='v0.1.0-beta.3'"));
}

#[cfg(unix)]
#[test]
fn installer_rollback_checks_that_the_previous_binary_runs() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("bin");
    fs::create_dir(&dest).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh");
    let script = fs::read_to_string(source)
        .unwrap()
        .replace("@MINISIGN_PUBLIC_KEY@", "RWtest")
        .replace("@DEVCODE_RELEASE_VERSION@", "v0.1.0");
    let installer = temp.path().join("install.sh");
    fs::write(&installer, script).unwrap();
    let binary = |name: &str, body: &str| {
        let path = dest.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let rollback = || {
        Command::new("sh")
            .arg(&installer)
            .arg("--rollback")
            .env("DEVCODE_INSTALL_DIR", &dest)
            .status()
            .unwrap()
            .success()
    };
    let read = |name: &str| fs::read_to_string(dest.join(name)).unwrap();
    binary("devcode", "echo current");
    fs::write(dest.join("devcode.NOTICES"), "current").unwrap();
    fs::write(dest.join("devcode.previous.NOTICES"), "previous").unwrap();

    binary("devcode.previous", "exit 1");
    assert!(!rollback());
    assert!(read("devcode").contains("echo current"));
    assert_eq!(read("devcode.NOTICES"), "current");
    assert!(!dest.join(".devcode-install-lock").exists());

    binary("devcode.previous", "echo previous");
    assert!(rollback());
    assert!(read("devcode").contains("echo previous"));
    assert_eq!(read("devcode.NOTICES"), "previous");
}
