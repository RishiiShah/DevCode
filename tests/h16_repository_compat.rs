use devcode::config::{detect_test_command, load_config};
use devcode::manifest::record::{capture, record_post};
use devcode::manifest::rollback;
use devcode::tools::grep::grep_search;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn offline_projects_discover_search_start_and_recover() {
    let temp = tempfile::tempdir().unwrap();
    std::env::set_var("DEVCODE_STATE_DIR", temp.path().join("state"));
    let projects = [
        ("rust", "Cargo.toml", "[package]\nname='invoice'\nversion='0.1.0'\nedition='2021'\n",
         "src/lib.rs", "pub fn calculateInvoiceTotal(n: i32) -> i32 { n + 1 }\n#[test] fn total() { assert_eq!(calculateInvoiceTotal(1), 2); }\n", "cargo test"),
        ("python", "pytest.ini", "[pytest]\ntestpaths = tests\n",
         "invoice/total.py", "def calculateInvoiceTotal(n):\n    return n + 1\n", "python3 -m pytest -q"),
        ("typescript", "package.json", r#"{"name":"invoice","scripts":{"test":"vitest run"}}"#,
         "src/total.ts", "export const calculateInvoiceTotal = (n: number) => n + 1;\n", "npm test"),
        ("go", "go.mod", "module example.org/invoice\n\ngo 1.22\n",
         "total.go", "package invoice\nfunc calculateInvoiceTotal(n int) int { return n + 1 }\n", "go test ./..."),
        ("java", "pom.xml", "<project><modelVersion>4.0.0</modelVersion><artifactId>invoice</artifactId></project>",
         "src/main/java/Total.java", "class Total { static int calculateInvoiceTotal(int n) { return n + 1; } }\n", "mvn test"),
        ("monorepo", "Makefile", "test:\n\tcargo test\n\tcd web && npm test\n",
         "services/billing/src/total.rs", "pub fn calculateInvoiceTotal(n: i32) -> i32 { n + 1 }\n", "make test"),
    ];
    for (name, marker, manifest, source, original, command) in projects {
        let root = temp.path().join(name);
        fs::create_dir(&root).unwrap();
        let status = Command::new("git")
            .args(["init", "--quiet"])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", temp.path().join("empty-git-config"))
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success());
        write(&root, ".gitignore", "generated/\n");
        write(&root, "generated/cache.txt", "calculateInvoiceTotal\n");
        write(&root, marker, manifest);
        write(&root, source, original);
        if name == "monorepo" {
            write(
                &root,
                "web/package.json",
                r#"{"scripts":{"test":"vitest run"}}"#,
            );
            write(
                &root,
                "services/billing/Cargo.toml",
                "[package]\nname='billing'\nversion='0.1.0'\n",
            );
        }
        assert_eq!(detect_test_command(&root), Some(command), "{name}");
        let config = devcode::tui::app::init_template("nim", Some(command)).unwrap();
        write(&root, ".devcode.json", &config);
        assert_eq!(
            load_config(&root)
                .unwrap()
                .verification
                .test_command
                .as_deref(),
            Some(command)
        );
        let result = grep_search(&root, "calculateInvoiceTotal", None, Some(5)).unwrap();
        assert!(result.contains(source), "{name}: {result}");
        assert!(!result.contains("generated/cache.txt"), "{name}: {result}");
        capture(&root, "compat", 0, &[Path::new(source)]).unwrap();
        write(&root, source, "changed\n");
        record_post(&root, "compat", 0).unwrap();
        rollback(&root, "compat", Some(0)).unwrap();
        assert_eq!(fs::read_to_string(root.join(source)).unwrap(), original);

        let started = Instant::now();
        let mut child = Command::new(env!("CARGO_BIN_EXE_devcode"))
            .args(["--plain"])
            .current_dir(&root)
            .env_clear()
            .env("HOME", temp.path())
            .env("DEVCODE_CONFIG_DIR", temp.path().join("config"))
            .env("DEVCODE_STATE_DIR", temp.path().join("state"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"/provider\n/exit\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("providers:"),
            "{name}"
        );
        eprintln!("{name} startup and plain command: {:?}", started.elapsed());
    }
}

#[test]
fn discovers_and_searches_the_existing_devcode_repository() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(detect_test_command(root).is_some());
    let result = grep_search(
        root,
        "pub fn detect_test_command",
        Some(Path::new("src/config.rs")),
        Some(5),
    )
    .unwrap();
    assert!(result.contains("src/config.rs"), "{result}");
}
