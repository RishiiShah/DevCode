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
fn prepare_release_pins_the_checksums_and_rejects_bad_inputs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path();
    let prepare = |tag: &str| {
        Command::new("sh")
            .arg(root.join("packaging/prepare-release.sh"))
            .arg(tag)
            .current_dir(work)
            .status()
            .unwrap()
            .success()
    };
    let targets = [
        "aarch64-apple-darwin",
        "aarch64-unknown-linux-gnu",
        "x86_64-unknown-linux-gnu",
        "x86_64-pc-windows-msvc",
    ];
    let tag = concat!("v", env!("CARGO_PKG_VERSION"));
    assert!(!prepare(tag), "archives are missing");
    assert!(!work.join("install.sh").exists());
    for target in targets {
        fs::write(work.join(format!("devcode-{target}.tar.gz")), target).unwrap();
    }
    assert!(!prepare("v0.0.1"));
    assert!(!work.join("install.sh").exists());
    assert!(prepare(tag));
    let installer = fs::read_to_string(work.join("install.sh")).unwrap();
    assert!(installer.contains(&format!("  VERSION='{tag}'\n")));
    for target in targets {
        let sum = format!("{:x}", Sha256::digest(target));
        let line = format!("  sha256_{}='{sum}'\n", target.replace('-', "_"));
        assert!(installer.contains(&line), "{line}");
    }
}

#[cfg(unix)]
#[test]
fn installer_rollback_checks_that_the_previous_binary_runs() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("bin");
    fs::create_dir(&dest).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh");
    let installer = temp.path().join("install.sh");
    fs::copy(source, &installer).unwrap();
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

#[test]
fn license_lists_name_exactly_the_locked_packages() {
    use std::collections::BTreeSet;
    let read = |path: &str| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        fs::read_to_string(root.join(path))
            .unwrap()
            .replace('\r', "")
    };
    let locked: BTreeSet<String> = read("Cargo.lock")
        .split("[[package]]\n")
        .skip(1)
        .filter_map(|block| {
            let mut lines = block.lines();
            let name = lines.next()?.split('"').nth(1)?;
            let version = lines.next()?.split('"').nth(1)?;
            (name != "devcode").then(|| format!("{name} {version}"))
        })
        .collect();
    let listed: BTreeSet<String> = read("packaging/locked-licenses.tsv")
        .lines()
        .skip(1)
        .map(|line| line.split('\t').take(2).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(listed, locked, "regenerate the lists: packaging/README.md");
    for line in read("packaging/third-party-licenses.tsv").lines().skip(1) {
        let package = line.split('\t').nth(1).unwrap();
        let mut words = package.split(' ');
        let name = words.next().unwrap();
        let version = words.next().unwrap().trim_start_matches('v');
        let notice = format!("\n{package}: ");
        assert!(
            name == "devcode" || locked.contains(&format!("{name} {version}")),
            "{package}"
        );
        assert!(
            name == "devcode" || read("devcode-THIRD-PARTY-NOTICES.txt").contains(&notice),
            "{package}"
        );
    }
}
