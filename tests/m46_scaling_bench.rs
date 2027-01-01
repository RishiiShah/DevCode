//! H6f: Repository scaling benchmarks (1K, 10K, 50K, 100K files).
//!
//! Default test runs 1K and 10K. Run the ignored 50K/100K test explicitly with:
//! `cargo test --release --test m46_scaling_bench -- --ignored --nocapture`

use devcode::agent::Tool;
use devcode::manifest::snapshot::snapshot_guard_set;
use devcode::tools::grep::grep_search;
use devcode::tools::GrepTool;
use serde_json::json;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

fn peak_rss_kb() -> u64 {
    #[cfg(unix)]
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            #[cfg(target_os = "macos")]
            {
                return (usage.ru_maxrss as u64) / 1024;
            }
            #[cfg(not(target_os = "macos"))]
            {
                return usage.ru_maxrss as u64;
            }
        }
    }
    0
}

fn build_fixture(root: &Path, count: usize) {
    let dirs = (count / 50).max(1);
    for d in 0..dirs {
        fs::create_dir_all(root.join(format!("src/pkg_{d:04}"))).unwrap();
    }
    for i in 0..count {
        let d = i % dirs;
        let path = root.join(format!("src/pkg_{d:04}/mod_{i:06}.rs"));
        let body = if i == count / 2 {
            format!(
                "pub fn target_needle_fn_{i}(x: i32) -> i32 {{\n    x + {i}\n}}\n// unique_exact_token_alpha\n"
            )
        } else {
            format!(
                "pub fn helper_fn_{i}(v: i32) -> i32 {{\n    let local_val = v.wrapping_add({i});\n    local_val\n}}\n"
            )
        };
        fs::write(path, body).unwrap();
    }
}

fn percentile_ms(samples: &mut [Duration], num: usize, den: usize) -> f64 {
    samples.sort();
    let idx = (samples.len().saturating_sub(1) * num) / den;
    samples[idx].as_secs_f64() * 1000.0
}

fn measure_search(trials: usize, mut f: impl FnMut() -> usize) -> serde_json::Value {
    let cold_start = Instant::now();
    let first_bytes = f();
    let cold_ms = cold_start.elapsed().as_secs_f64() * 1000.0;

    let mut warm = Vec::with_capacity(trials);
    for _ in 0..trials {
        let start = Instant::now();
        let _ = f();
        warm.push(start.elapsed());
    }
    json!({
        "cold_ms": (cold_ms * 100.0).round() / 100.0,
        "warm_median_ms": (percentile_ms(&mut warm, 1, 2) * 100.0).round() / 100.0,
        "warm_p95_ms": (percentile_ms(&mut warm, 95, 100) * 100.0).round() / 100.0,
        "result_bytes": first_bytes,
    })
}

fn run_tier(file_count: usize, trials: usize, include_snapshot: bool) -> serde_json::Value {
    let dir = tempfile::tempdir().unwrap();
    let build_start = Instant::now();
    build_fixture(dir.path(), file_count);
    let build_ms = build_start.elapsed().as_secs_f64() * 1000.0;
    let needle_idx = file_count / 2;
    let symbol = format!("target_needle_fn_{needle_idx}");
    let path_query = format!(
        "pkg_{:04}/mod_{needle_idx:06}.rs",
        needle_idx % (file_count / 50).max(1)
    );

    let exact = measure_search(trials, || {
        grep_search(dir.path(), "unique_exact_token_alpha", None, Some(10))
            .unwrap()
            .len()
    });
    let grep = GrepTool {
        root: dir.path().to_path_buf(),
    };
    let symbol_args = json!({"pattern": symbol, "mode": "symbol", "max_results": 10}).to_string();
    let sym = measure_search(trials, || grep.execute(&symbol_args).unwrap().len());
    let path_res = measure_search(trials, || {
        grep_search(dir.path(), &path_query, None, Some(10))
            .unwrap()
            .len()
    });
    let multi = measure_search(trials, || {
        grep_search(dir.path(), "target needle alpha", None, Some(10))
            .unwrap()
            .len()
    });
    let zero = measure_search(trials, || {
        grep_search(dir.path(), "definitely_absent_xyz_99999", None, Some(10))
            .unwrap()
            .len()
    });

    let snapshot = if include_snapshot {
        let snap_start = Instant::now();
        let snap = snapshot_guard_set(dir.path(), None);
        let cold_snap_ms = snap_start.elapsed().as_secs_f64() * 1000.0;
        match snap {
            Ok(s) => {
                let warm_start = Instant::now();
                let warm = snapshot_guard_set(dir.path(), Some(&s));
                let warm_snap_ms = warm_start.elapsed().as_secs_f64() * 1000.0;
                json!({
                    "ok": warm.is_ok(),
                    "cold_ms": (cold_snap_ms * 100.0).round() / 100.0,
                    "warm_reuse_ms": (warm_snap_ms * 100.0).round() / 100.0,
                    "entries": s.files.len(),
                    "total_blob_bytes": s.total_blob_bytes,
                })
            }
            Err(e) => json!({
                "ok": false,
                "cold_ms": (cold_snap_ms * 100.0).round() / 100.0,
                "error": e.to_string(),
            }),
        }
    } else {
        json!({"skipped": true})
    };

    json!({
        "files": file_count,
        "fixture_build_ms": (build_ms * 100.0).round() / 100.0,
        "peak_rss_kb": peak_rss_kb(),
        "exact": exact,
        "symbol": sym,
        "path": path_res,
        "multi_token": multi,
        "zero_result": zero,
        "snapshot": snapshot,
    })
}

#[test]
fn h6f_scaling_1k_and_10k() {
    let r1k = run_tier(1_000, 5, true);
    let r10k = run_tier(10_000, 3, true);
    eprintln!(
        "{}",
        json!({"suite": "H6f-scaling-1k-10k", "results": [r1k, r10k]})
    );
}

#[test]
#[ignore = "heavy 50K/100K file fixture; run explicitly with --ignored"]
fn h6f_scaling_50k_and_100k() {
    let r50k = run_tier(50_000, 3, false);
    let r100k = run_tier(100_000, 3, false);
    eprintln!(
        "{}",
        json!({"suite": "H6f-scaling-50k-100k", "results": [r50k, r100k]})
    );
}

#[test]
fn h9j_parallel_search_workers() {
    use ignore::WalkBuilder;
    use regex::Regex;
    use std::sync::{Arc, Mutex};

    let dir = tempfile::tempdir().unwrap();
    let count = 10_000usize;
    build_fixture(dir.path(), count);
    let re = Regex::new("unique_exact_token_alpha").unwrap();

    let mut rows = Vec::new();
    for threads in [1usize, 2, 4, 8] {
        let mut samples = Vec::with_capacity(3);
        let mut hits = 0usize;
        for _ in 0..3 {
            let start = Instant::now();
            let found = Arc::new(Mutex::new(Vec::<(String, usize)>::new()));
            let canonical_root = fs::canonicalize(dir.path()).unwrap();
            let mut builder = WalkBuilder::new(dir.path());
            builder.hidden(false).git_ignore(true).threads(threads);
            let walker = builder.build_parallel();
            walker.run(|| {
                let re = re.clone();
                let found = Arc::clone(&found);
                let canonical_root = canonical_root.clone();
                Box::new(move |entry| {
                    let Ok(entry) = entry else {
                        return ignore::WalkState::Continue;
                    };
                    if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                        return ignore::WalkState::Continue;
                    }
                    let path = entry.path();
                    let Ok(resolved) = fs::canonicalize(path) else {
                        return ignore::WalkState::Continue;
                    };
                    if resolved.strip_prefix(&canonical_root).is_err() {
                        return ignore::WalkState::Continue;
                    }
                    if let Ok(bytes) = fs::read(path) {
                        let content = String::from_utf8_lossy(&bytes);
                        for (idx, line) in content.lines().enumerate() {
                            if re.is_match(line) {
                                found
                                    .lock()
                                    .unwrap()
                                    .push((path.to_string_lossy().into_owned(), idx + 1));
                            }
                        }
                    }
                    ignore::WalkState::Continue
                })
            });
            let mut vec = found.lock().unwrap().clone();
            vec.sort();
            hits = vec.len();
            samples.push(start.elapsed());
        }
        rows.push(json!({
            "threads": threads,
            "hits": hits,
            "median_ms": (percentile_ms(&mut samples, 1, 2) * 100.0).round() / 100.0,
            "p95_ms": (percentile_ms(&mut samples, 95, 100) * 100.0).round() / 100.0,
        }));
    }
    eprintln!(
        "{}",
        json!({"suite": "H9j-parallel-search-10k", "files": count, "workers": rows})
    );
}
