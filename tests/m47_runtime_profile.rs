//! H9a–H9h: Runtime efficiency profiling harness (baseline before any production changes).

use devcode::agent::{
    run_agent_with_config, CancelToken, LoopLimits, Response, ScriptedModel, ToolCall,
    ToolRegistry, Usage,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::manifest::snapshot::snapshot_guard_set;
use devcode::profile::Profile;
use devcode::tools::read::read_file;
use devcode::tools::{registry_with_context, MutationContext};
use serde_json::json;
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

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

fn build_files(root: &Path, count: usize, size_bytes: usize) {
    fs::create_dir_all(root.join("src")).unwrap();
    let payload = "x".repeat(size_bytes);
    for i in 0..count {
        fs::write(root.join(format!("src/file_{i:04}.txt")), &payload).unwrap();
    }
}

fn test_config() -> Config {
    Config::default()
}

fn make_registry(root: &Path) -> ToolRegistry {
    registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "h9-profile".into(),
        ApprovalPrompt::new(Cursor::new(Vec::new()), Sink::default(), true, true),
    ))
}

#[test]
fn h9_runtime_profile_baseline() {
    // H9a: Sequential vs parallel read_file across 40 files (64 KB each).
    let read_dir = tempfile::tempdir().unwrap();
    build_files(read_dir.path(), 40, 64 * 1024);
    let seq_start = Instant::now();
    let mut seq_bytes = 0usize;
    for i in 0..40 {
        let p = format!("src/file_{i:04}.txt");
        seq_bytes += read_file(read_dir.path(), Path::new(&p), None, None)
            .unwrap()
            .len();
    }
    let seq_ms = seq_start.elapsed().as_secs_f64() * 1000.0;

    let par_start = Instant::now();
    let par_bytes: usize = thread::scope(|s| {
        let handles: Vec<_> = (0..4)
            .map(|chunk| {
                let root = read_dir.path();
                s.spawn(move || {
                    let mut sum = 0usize;
                    for i in (chunk * 10)..((chunk + 1) * 10) {
                        let p = format!("src/file_{i:04}.txt");
                        sum += read_file(root, Path::new(&p), None, None).unwrap().len();
                    }
                    sum
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).sum()
    });
    let par_ms = par_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(seq_bytes, par_bytes);

    // H9c: Snapshot cold vs warm reuse vs 1-file incremental across 1,000 files.
    let snap_dir = tempfile::tempdir().unwrap();
    build_files(snap_dir.path(), 1_000, 1_024);
    let snap_cold_start = Instant::now();
    let snap1 = snapshot_guard_set(snap_dir.path(), None).unwrap();
    let snap_cold_ms = snap_cold_start.elapsed().as_secs_f64() * 1000.0;

    let snap_warm_start = Instant::now();
    let snap2 = snapshot_guard_set(snap_dir.path(), Some(&snap1)).unwrap();
    let snap_warm_ms = snap_warm_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(snap1.files.len(), snap2.files.len());

    fs::write(snap_dir.path().join("src/file_0500.txt"), "changed").unwrap();
    let snap_inc_start = Instant::now();
    let _snap3 = snapshot_guard_set(snap_dir.path(), Some(&snap2)).unwrap();
    let snap_inc_ms = snap_inc_start.elapsed().as_secs_f64() * 1000.0;

    // H9g: ToolRegistry creation + repeated schemas() serialization (100x).
    let reg_start = Instant::now();
    let reg = make_registry(snap_dir.path());
    let reg_init_ms = reg_start.elapsed().as_secs_f64() * 1000.0;

    let ser_start = Instant::now();
    let mut total_ser_bytes = 0usize;
    for _ in 0..100 {
        total_ser_bytes += serde_json::to_string(&reg.schemas()).unwrap().len();
    }
    let ser_100x_ms = ser_start.elapsed().as_secs_f64() * 1000.0;

    // H9d & H9e: 100-turn extended session context construction + RSS delta.
    let sess_dir = tempfile::tempdir().unwrap();
    build_files(sess_dir.path(), 100, 1_200);
    let rss_before_kb = peak_rss_kb();
    let mut replies = Vec::new();
    for i in 0..100 {
        replies.push(Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: format!("read_{i}"),
                name: "read_file".into(),
                arguments: json!({"path": format!("src/file_{i:04}.txt")}).to_string(),
                thought_signature: None,
            }],
            usage: Usage::default(),
        }));
    }
    replies.push(Ok(Response {
        text: Some("done".into()),
        tool_calls: Vec::new(),
        usage: Usage::default(),
    }));
    let model = ScriptedModel::new(replies);
    let cfg = test_config();
    let sess_reg = make_registry(sess_dir.path());
    let limits = LoopLimits {
        max_steps: 110,
        context_window: Some(128_000),
        ..Default::default()
    };
    let sess_start = Instant::now();
    let res = run_agent_with_config(
        Profile::Build,
        &model,
        &sess_reg,
        "read 100 files",
        &limits,
        sess_dir.path(),
        &cfg,
    );
    let sess_ms = sess_start.elapsed().as_secs_f64() * 1000.0;
    let rss_after_kb = peak_rss_kb();
    assert!(res.is_ok(), "unexpected error: {:?}", res.err());

    // H9f: Cancellation responsiveness (pre-cancelled + mid-turn cancel).
    let cancel = CancelToken::new();
    cancel.cancel();
    let cancel_limits = LoopLimits {
        cancel: Some(cancel),
        ..limits.clone()
    };
    let cancel_start = Instant::now();
    let cancel_res = run_agent_with_config(
        Profile::Build,
        &ScriptedModel::new(vec![Ok(Response {
            text: Some("never".into()),
            tool_calls: Vec::new(),
            usage: Usage::default(),
        })]),
        &sess_reg,
        "cancel me",
        &cancel_limits,
        sess_dir.path(),
        &cfg,
    );
    let cancel_ms = cancel_start.elapsed().as_secs_f64() * 1000.0;
    assert!(cancel_res.is_ok());

    // H9h: SSE parser time to first emitted chunk.
    let mut parser = devcode::agent::sse::SseParser::new();
    let mut got_chunk = false;
    let sse_start = Instant::now();
    parser
        .push(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
            &mut |_event, _data| {
                got_chunk = true;
                Ok(true)
            },
        )
        .unwrap();
    let sse_first_us = sse_start.elapsed().as_secs_f64() * 1_000_000.0;
    assert!(got_chunk);

    eprintln!(
        "{}",
        json!({
            "suite": "H9-runtime-profile-baseline",
            "h9a_read_40x64kb": {
                "seq_ms": (seq_ms * 100.0).round() / 100.0,
                "par_4t_ms": (par_ms * 100.0).round() / 100.0,
                "speedup": (seq_ms / par_ms.max(0.01) * 100.0).round() / 100.0,
            },
            "h9c_snapshot_1000_files": {
                "cold_ms": (snap_cold_ms * 100.0).round() / 100.0,
                "warm_reuse_ms": (snap_warm_ms * 100.0).round() / 100.0,
                "incremental_1_changed_ms": (snap_inc_ms * 100.0).round() / 100.0,
                "entries": snap1.files.len(),
                "total_blob_bytes": snap1.total_blob_bytes,
            },
            "h9d_h9e_100_turn_session": {
                "duration_ms": (sess_ms * 100.0).round() / 100.0,
                "rss_before_kb": rss_before_kb,
                "rss_after_kb": rss_after_kb,
                "rss_delta_kb": rss_after_kb.saturating_sub(rss_before_kb),
            },
            "h9f_cancellation_ms": (cancel_ms * 100.0).round() / 100.0,
            "h9g_registry_and_schemas": {
                "init_ms": (reg_init_ms * 100.0).round() / 100.0,
                "serialize_100x_ms": (ser_100x_ms * 100.0).round() / 100.0,
                "total_ser_bytes": total_ser_bytes,
            },
            "h9h_sse_first_event_us": (sse_first_us * 100.0).round() / 100.0,
        })
    );
}
