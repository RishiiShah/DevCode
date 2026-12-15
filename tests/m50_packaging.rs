use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn packaging_shell_scripts_pass_syntax_check() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let status = Command::new("sh")
        .arg("-n")
        .arg(root.join("install.sh"))
        .arg(root.join("packaging/prepare-release.sh"))
        .arg(root.join("packaging/test-installer.sh"))
        .status()
        .expect("sh syntax check");
    assert!(status.success());
}

#[test]
fn prepare_release_generates_checksums_and_pins_public_key_and_rejects_bad_inputs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path();

    // Valid minisign public key format: line 2 is RW + 54 base64 chars (56 total).
    let pubkey_file = work.join("test.pub");
    let pubkey = "RWR0ZXN0cHVibGlja2V5MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2";
    assert_eq!(pubkey.len(), 56);
    fs::write(
        &pubkey_file,
        format!("untrusted comment: minisign public key\n{pubkey}\n"),
    )
    .unwrap();

    // Missing archives must fail.
    let missing = Command::new("sh")
        .arg(root.join("packaging/prepare-release.sh"))
        .arg(&pubkey_file)
        .current_dir(work)
        .output()
        .unwrap();
    assert!(!missing.status.success());

    for target in [
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
    ] {
        fs::write(
            work.join(format!("devcode-{target}.tar.gz")),
            b"archive-bytes",
        )
        .unwrap();
    }

    let ok = Command::new("sh")
        .arg(root.join("packaging/prepare-release.sh"))
        .arg(&pubkey_file)
        .current_dir(work)
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );

    let sums = fs::read_to_string(work.join("SHA256SUMS")).unwrap();
    assert_eq!(sums.lines().count(), 4, "{sums}");
    assert!(sums.contains("devcode-aarch64-apple-darwin.tar.gz"));
    let installer = fs::read_to_string(work.join("install.sh")).unwrap();
    assert!(installer.contains(pubkey));
    assert!(!installer.contains("@MINISIGN_PUBLIC_KEY@"));

    // Invalid key length must be rejected before generating output.
    let bad_dir = tempfile::tempdir().unwrap();
    let bad_pub = bad_dir.path().join("bad.pub");
    fs::write(&bad_pub, "comment\nRWshort\n").unwrap();
    let bad = Command::new("sh")
        .arg(root.join("packaging/prepare-release.sh"))
        .arg(&bad_pub)
        .current_dir(bad_dir.path())
        .output()
        .unwrap();
    assert!(!bad.status.success());
}
