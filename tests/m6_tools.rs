use devcode::agent::Tool;
use devcode::tools::{glob_paths, grep_search, read_file, ToolError};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[test]
fn test_gitignore_is_respected() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    fs::write(root.join(".gitignore"), "ignored_dir/\n*.secret\n").unwrap();
    fs::create_dir_all(root.join("ignored_dir")).unwrap();
    fs::write(root.join("ignored_dir").join("file.rs"), "fn ignored() {}").unwrap();
    fs::write(root.join("passwords.secret"), "supersecret").unwrap();
    fs::write(root.join("main.rs"), "fn main() {}").unwrap();

    let matched_glob = glob_paths(root, "**/*").unwrap();
    assert!(matched_glob.contains(&PathBuf::from("main.rs")));
    assert!(!matched_glob.contains(&PathBuf::from("ignored_dir/file.rs")));
    assert!(!matched_glob.contains(&PathBuf::from("passwords.secret")));

    let grep_res = grep_search(root, "supersecret", None, None).unwrap();
    assert!(grep_res.contains("No matches found"));
}

#[test]
fn test_path_outside_root_is_denied() {
    let temp_root = tempfile::tempdir().unwrap();
    let temp_outside = tempfile::tempdir().unwrap();
    fs::write(temp_outside.path().join("outside.txt"), "outside data").unwrap();

    let res = read_file(temp_root.path(), Path::new("../outside.txt"), None, None);
    assert!(
        matches!(res, Err(ToolError::Guard(_))),
        "reading outside root must be denied via guard"
    );

    let grep_res = grep_search(temp_root.path(), "outside", Some(temp_outside.path()), None);
    assert!(
        matches!(grep_res, Err(ToolError::Guard(_))),
        "grepping outside root must be denied via guard"
    );
}

#[test]
fn test_line_slicing_is_exact_1_based_inclusive() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let content = "line 1: alpha\nline 2: beta\nline 3: gamma\nline 4: delta\nline 5: epsilon\n";
    fs::write(root.join("test.txt"), content).unwrap();

    let slice = read_file(root, Path::new("test.txt"), Some(2), Some(4)).unwrap();
    assert!(slice.contains("   2 | line 2: beta"));
    assert!(slice.contains("   3 | line 3: gamma"));
    assert!(slice.contains("   4 | line 4: delta"));
    assert!(!slice.contains("line 1: alpha"));
    assert!(!slice.contains("line 5: epsilon"));

    let full = read_file(root, Path::new("test.txt"), None, None).unwrap();
    assert!(full.contains("   1 | line 1: alpha"));
    assert!(full.contains("   5 | line 5: epsilon"));

    let err = read_file(root, Path::new("test.txt"), Some(5), Some(2));
    assert!(matches!(err, Err(ToolError::InvalidRange(_))));
}

#[test]
fn test_binary_files_are_reported_not_dumped() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let mut binary_bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x00, 0x00, 0x00];
    binary_bytes.extend_from_slice(b"fake PNG binary data");
    fs::write(root.join("image.png"), &binary_bytes).unwrap();

    let read_res = read_file(root, Path::new("image.png"), None, None).unwrap();
    assert!(
        read_res.contains("[binary file:"),
        "binary file read must report metadata, got: {}",
        read_res
    );
    assert!(!read_res.contains("fake PNG binary data"));
}

#[test]
fn test_grep_latency_on_1200_files_fixture_warm() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let sub = root.join("src");
    fs::create_dir_all(&sub).unwrap();

    for i in 0..1200 {
        let content = if i == 500 || i == 1000 {
            format!("// file {}\nfn target_symbol_here() {{}}\n", i)
        } else {
            format!("// file {}\nfn standard_function_{}() {{}}\n", i, i)
        };
        fs::write(sub.join(format!("file_{:04}.rs", i)), content).unwrap();
    }

    let _ = grep_search(root, "target_symbol_here", None, None).unwrap();

    let start = Instant::now();
    let res = grep_search(root, "target_symbol_here", None, None).unwrap();
    let duration = start.elapsed();

    assert!(res.contains("target_symbol_here"));
    assert!(res.contains("file_0500.rs"));
    assert!(res.contains("file_1000.rs"));

    println!(
        "CBU §4.1 grep latency on warm 1,200-file fixture: {:?} (target <= 150ms)",
        duration
    );
}

#[cfg(unix)]
#[test]
fn grep_skips_symlinks_pointing_outside_workspace() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    fs::write(&secret, "TOPSECRET_LINE\n").unwrap();
    std::os::unix::fs::symlink(&secret, ws.path().join("leak.txt")).unwrap();
    fs::write(ws.path().join("safe.txt"), "visible\n").unwrap();

    let res = grep_search(ws.path(), "TOPSECRET_LINE", None, None).unwrap();
    assert!(
        !res.contains("TOPSECRET_LINE"),
        "grep leaked outside workspace via symlink: {res}"
    );
}

#[cfg(unix)]
#[test]
fn dangling_symlink_cannot_hide_an_outside_parent() {
    use std::os::unix::fs::symlink;
    let workspace = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), workspace.path().join("pivot")).unwrap();
    symlink("pivot/new.txt", workspace.path().join("link")).unwrap();
    assert!(devcode::guard::check_write_path(workspace.path(), Path::new("link")).is_err());
    assert!(!outside.path().join("new.txt").exists());

    std::fs::write(workspace.path().join("target"), "content").unwrap();
    symlink("target", workspace.path().join("valid")).unwrap();
    assert_eq!(
        devcode::guard::check_write_path(workspace.path(), Path::new("valid")).unwrap(),
        workspace.path().join("target").canonicalize().unwrap()
    );
    assert!(devcode::guard::check_write_path(workspace.path(), Path::new("new.txt")).is_ok());
}

#[test]
fn oversized_files_are_reported_and_skipped_by_search() {
    let ws = tempfile::tempdir().unwrap();
    let large = ws.path().join("large.txt");
    std::fs::File::create(&large)
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();
    std::fs::write(ws.path().join("small.txt"), "needle\n").unwrap();
    assert!(read_file(ws.path(), Path::new("large.txt"), None, None).is_err());
    let result = grep_search(ws.path(), "needle", None, None).unwrap();
    assert!(result.contains("small.txt"));
    assert!(result.contains("Skipped 1 files"), "{result}");
}

#[test]
fn read_single_long_line_reports_truncation_notice() {
    let ws = tempfile::tempdir().unwrap();
    let long_line = "x".repeat(60_000);
    fs::write(ws.path().join("long.txt"), &long_line).unwrap();
    let out = read_file(ws.path(), Path::new("long.txt"), None, None).unwrap();
    assert!(
        out.contains("single line truncated"),
        "expected single line truncation notice, got tail: {}",
        &out[out.len().saturating_sub(200)..]
    );
}

#[test]
fn grep_reports_scan_cap_when_over_4000_matches() {
    let ws = tempfile::tempdir().unwrap();
    let mut big = String::new();
    for _ in 0..4200 {
        big.push_str("NEEDLE\n");
    }
    fs::write(ws.path().join("big.txt"), &big).unwrap();
    let out = grep_search(ws.path(), "NEEDLE", None, Some(10)).unwrap();
    assert!(
        out.contains("scan cap of 4000 reached"),
        "expected scan cap notice in grep output: {out}"
    );
}

#[test]
fn grep_scan_cap_keeps_best_ranked_matches_past_4000_lines() {
    let ws = tempfile::tempdir().unwrap();
    let mut big = String::new();
    for _ in 0..4200 {
        big.push_str("needle\n");
    }
    big.push_str("fn needle() { needle }\n");
    fs::write(ws.path().join("big.txt"), &big).unwrap();
    for run in 0..3 {
        let out = grep_search(ws.path(), "needle", None, Some(5)).unwrap();
        assert!(
            out.contains("scan cap of 4000 reached"),
            "run {run}: expected scan cap notice: {out}"
        );
        assert!(
            out.lines().next().unwrap().contains("big.txt:4201:"),
            "run {run}: best-ranked definition after 4,000 lines must be kept:\n{out}"
        );
    }
}

#[test]
fn grep_capped_results_are_deterministic_across_runs() {
    let ws = tempfile::tempdir().unwrap();
    let mut body = String::new();
    for i in 0..4200 {
        body.push_str(&format!("needle line_{i}\n"));
    }
    for f in 0..6 {
        fs::write(ws.path().join(format!("big_{f}.txt")), &body).unwrap();
    }
    fs::write(ws.path().join("z_def.rs"), "fn needle() { needle }\n").unwrap();
    let first = grep_search(ws.path(), "needle", None, Some(20)).unwrap();
    assert!(
        first.contains("z_def.rs:1:"),
        "high-ranked match must not be dropped by the cap:\n{first}"
    );
    for run in 1..8 {
        let out = grep_search(ws.path(), "needle", None, Some(20)).unwrap();
        assert_eq!(first, out, "capped grep output changed on run {run}");
    }
}

#[test]
fn grep_symbol_mode_honors_offset_pagination() {
    let ws = tempfile::tempdir().unwrap();
    for name in ["a.rs", "b.rs", "c.rs"] {
        fs::write(ws.path().join(name), "fn target() {}\n").unwrap();
    }
    let tool = devcode::tools::GrepTool {
        root: ws.path().to_path_buf(),
    };
    let page = tool
        .execute(r#"{"pattern":"target","mode":"symbol","offset":1,"max_results":1}"#)
        .unwrap();
    assert!(
        page.contains("offset=2"),
        "symbol mode must paginate with offset=2:\n{page}"
    );
    assert!(
        !page.contains("a.rs:"),
        "offset=1 must skip the first ranked match:\n{page}"
    );
    assert!(
        page.contains("b.rs:"),
        "offset=1 must return the second ranked match:\n{page}"
    );
}

#[test]
fn grep_honors_cancelled_token() {
    let ws = tempfile::tempdir().unwrap();
    fs::write(ws.path().join("a.txt"), "needle\n").unwrap();
    let cancel = devcode::agent::CancelToken::new();
    cancel.cancel();
    let tool = devcode::tools::GrepTool {
        root: ws.path().to_path_buf(),
    };
    let res = tool.execute_classified_cancellable(r#"{"pattern":"needle"}"#, Some(&cancel));
    assert!(
        matches!(res, Err(ToolError::Execution(_))),
        "cancelled token must stop grep before results: {res:?}"
    );
    let sym = tool
        .execute_classified_cancellable(r#"{"pattern":"needle","mode":"symbol"}"#, Some(&cancel));
    assert!(matches!(sym, Err(ToolError::Execution(_))), "{sym:?}");
    let deps = tool.execute_classified_cancellable(
        r#"{"pattern":"a.txt","path":"a.txt","mode":"deps"}"#,
        Some(&cancel),
    );
    assert!(matches!(deps, Err(ToolError::Execution(_))), "{deps:?}");
}

#[test]
fn grep_excludes_devcode_and_git_directories() {
    let ws = tempfile::tempdir().unwrap();
    fs::create_dir_all(ws.path().join(".devcode")).unwrap();
    fs::create_dir_all(ws.path().join(".git")).unwrap();
    fs::write(ws.path().join(".devcode/secret.txt"), "HIDDEN_NEEDLE\n").unwrap();
    fs::write(ws.path().join(".git/config"), "HIDDEN_NEEDLE\n").unwrap();
    fs::write(ws.path().join("visible.txt"), "VISIBLE_NEEDLE\n").unwrap();
    let out = grep_search(ws.path(), "HIDDEN_NEEDLE", None, None).unwrap();
    assert!(
        out.contains("No matches found"),
        "excluded dir leaked: {out}"
    );
    let out = grep_search(ws.path(), "VISIBLE_NEEDLE", None, None).unwrap();
    assert!(
        out.contains("visible.txt:1:"),
        "visible file missing: {out}"
    );
}
