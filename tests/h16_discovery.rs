use devcode::gate::GateError;
use devcode::tui::app::detect_test_command;
use std::fs;

#[test]
fn detects_only_supported_project_test_commands() {
    for (files, expected) in [
        (
            vec![("Cargo.toml", "[package]\nname = 'example'\n")],
            Some("cargo test"),
        ),
        (
            vec![("go.mod", "module example.org/app\n")],
            Some("go test ./..."),
        ),
        (
            vec![("package.json", r#"{"scripts":{"test":"vitest run"}}"#)],
            Some("npm test"),
        ),
        (
            vec![(
                "package.json",
                r#"{"scripts":{"test":"echo Error: no test specified && exit 1"}}"#,
            )],
            None,
        ),
        (vec![("package.json", "{broken")], None),
        (
            vec![("pyproject.toml", "[project]\nname = 'example'\n")],
            None,
        ),
        (
            vec![("pytest.ini", "[pytest]\n")],
            Some("python3 -m pytest -q"),
        ),
        (vec![("pom.xml", "<project/> ")], Some("mvn test")),
        (vec![("build.gradle", "plugins {}")], Some("gradle test")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            fs::write(dir.path().join(name), content).unwrap();
        }
        assert_eq!(
            detect_test_command(dir.path()),
            expected,
            "{}",
            dir.path().display()
        );
    }
}

#[test]
fn guidance_preserves_explicit_command_and_policy() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("Cargo.toml"), "").unwrap();
    for error in [
        GateError::TestCommandNotRun,
        GateError::TestCommandStale,
        GateError::TestCommandFailed(2),
    ] {
        let message = error.guidance(dir.path(), Some("cargo test --locked"));
        assert!(message.contains("cargo test --locked"));
        assert!(!message.contains("`cargo test`"));
    }
    let message = GateError::TestCommandNotRun.guidance(dir.path(), None);
    assert!(message.contains("No test command is configured"));
    assert!(message.contains("`cargo test`"));
    let message = GateError::PolicyTampering("changed policy".into()).guidance(dir.path(), None);
    assert!(message.contains("changed policy"));
    assert!(!message.contains("cargo test"));
    let message = GateError::MissingTestAssertion("add or update a test".into())
        .guidance(dir.path(), Some("cargo test --locked"));
    assert!(message.contains("add or update a test"));
    assert!(message.contains("cargo test --locked"));
}

#[test]
fn respects_package_manager_and_java_wrappers() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"scripts":{"test":"vitest"}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("pnpm-lock.yaml"), "").unwrap();
    assert_eq!(detect_test_command(dir.path()), Some("pnpm test"));
    fs::remove_file(dir.path().join("package.json")).unwrap();
    fs::write(dir.path().join("pom.xml"), "").unwrap();
    fs::write(dir.path().join("mvnw"), "").unwrap();
    let expected = if cfg!(windows) {
        ".\\mvnw.cmd test"
    } else {
        "./mvnw test"
    };
    assert_eq!(detect_test_command(dir.path()), Some(expected));
}

#[test]
fn recognizes_unittest_and_root_aggregate_without_guessing() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("tests")).unwrap();
    fs::write(dir.path().join("tests/test_total.py"), "import unittest\n").unwrap();
    assert_eq!(
        detect_test_command(dir.path()),
        Some("python3 -m unittest discover -s tests")
    );
    fs::write(dir.path().join("Cargo.toml"), "").unwrap();
    fs::write(dir.path().join("Makefile"), "test:=not a target\n").unwrap();
    assert_eq!(detect_test_command(dir.path()), Some("cargo test"));
    fs::write(dir.path().join("Makefile"), "test:\n\tcargo test\n").unwrap();
    assert_eq!(detect_test_command(dir.path()), Some("make test"));
}

#[test]
fn skips_placeholder_scripts_when_another_root_project_has_tests() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"scripts":{"test":"echo no test specified"}}"#,
    )
    .unwrap();
    fs::write(dir.path().join("go.mod"), "module example.org/service\n").unwrap();
    assert_eq!(detect_test_command(dir.path()), Some("go test ./..."));
}

#[cfg(unix)]
#[test]
fn ignores_symlinked_project_markers() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("other"), r#"{"scripts":{"test":"true"}}"#).unwrap();
    std::os::unix::fs::symlink("other", dir.path().join("package.json")).unwrap();
    assert_eq!(detect_test_command(dir.path()), None);
}
