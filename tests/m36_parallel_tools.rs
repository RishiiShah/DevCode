use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use devcode::agent::{
    run_agent_loop, run_agent_with_config, CancelToken, ExitReason, LoopLimits, Response,
    ScriptedModel, Tool, ToolCall, ToolRegistry, Usage,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::profile::Profile;
use devcode::tools::{registry_with_context, MutationContext};

struct SlowReadTool {
    delay: Duration,
    active: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    order: Arc<Mutex<Vec<String>>>,
}

impl Tool for SlowReadTool {
    fn name(&self) -> &str {
        "read_file"
    }
    fn description(&self) -> &str {
        "slow read probe"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"id":{"type":"string"}}})
    }
    fn is_read_only(&self) -> bool {
        true
    }
    fn execute(&self, arguments: &str) -> Result<String, String> {
        let cur = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(cur, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        self.active.fetch_sub(1, Ordering::SeqCst);
        let id = serde_json::from_str::<serde_json::Value>(arguments)
            .ok()
            .and_then(|v| v.get("id").and_then(|s| s.as_str()).map(str::to_owned))
            .unwrap_or_else(|| arguments.to_owned());
        self.order.lock().unwrap().push(id.clone());
        Ok(format!("ok:{id}"))
    }
}

struct SerialMutateTool {
    active_reads: Arc<AtomicUsize>,
    active_writes: Arc<AtomicUsize>,
    overlap_detected: Arc<AtomicUsize>,
    events: Arc<Mutex<Vec<String>>>,
}

impl Tool for SerialMutateTool {
    fn name(&self) -> &str {
        "write_file"
    }
    fn description(&self) -> &str {
        "serialized write probe"
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"id":{"type":"string"}}})
    }
    fn execute(&self, arguments: &str) -> Result<String, String> {
        let w = self.active_writes.fetch_add(1, Ordering::SeqCst) + 1;
        if w > 1 || self.active_reads.load(Ordering::SeqCst) > 0 {
            self.overlap_detected.fetch_add(1, Ordering::SeqCst);
        }
        std::thread::sleep(Duration::from_millis(20));
        self.active_writes.fetch_sub(1, Ordering::SeqCst);
        let id = serde_json::from_str::<serde_json::Value>(arguments)
            .ok()
            .and_then(|v| v.get("id").and_then(|s| s.as_str()).map(str::to_owned))
            .unwrap_or_default();
        self.events.lock().unwrap().push(format!("write:{id}"));
        Ok(format!("wrote:{id}"))
    }
}

#[test]
fn independent_reads_run_concurrently_with_bounded_workers_and_deterministic_order() {
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let order = Arc::new(Mutex::new(Vec::new()));

    let mut reg = ToolRegistry::new();
    reg.register(SlowReadTool {
        delay: Duration::from_millis(60),
        active: Arc::clone(&active),
        peak: Arc::clone(&peak),
        order: Arc::clone(&order),
    });

    // 8 reads * 60ms = 480ms sequential; bounded <= 4 workers should complete in <= 220ms
    // (2 waves of <= 4) with peak concurrency in 2..=4.
    let calls: Vec<ToolCall> = (0..8)
        .map(|i| ToolCall {
            id: format!("c{i}"),
            name: "read_file".into(),
            arguments: serde_json::json!({"id": format!("item_{i}")}).to_string(),
            thought_signature: None,
        })
        .collect();

    let model = ScriptedModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: calls,
            usage: Usage::reported(20, 10),
        }),
        Ok(Response {
            text: Some("done".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(30, 5),
        }),
    ]);

    let start = Instant::now();
    let res = run_agent_loop(
        Profile::Ask,
        &model,
        &reg,
        "parallel reads",
        &LoopLimits::default(),
    )
    .expect("run");
    let elapsed = start.elapsed();

    let peak_val = peak.load(Ordering::SeqCst);
    assert!(
        (2..=4).contains(&peak_val),
        "expected bounded concurrency in 2..=4, got {peak_val}"
    );
    assert!(
        elapsed < Duration::from_millis(320),
        "expected parallel speedup over 480ms sequential, took {elapsed:?}"
    );

    let tool_msgs: Vec<_> = res
        .messages
        .iter()
        .filter(|m| m.tool_call_id.is_some())
        .collect();
    assert_eq!(tool_msgs.len(), 8);
    for (i, msg) in tool_msgs.iter().enumerate() {
        assert_eq!(msg.tool_call_id.as_deref(), Some(format!("c{i}").as_str()));
        assert_eq!(msg.content, format!("ok:item_{i}"));
    }
}

#[test]
fn mutations_stay_serialized_across_read_barriers_and_preserve_real_edits() {
    let active_reads = Arc::new(AtomicUsize::new(0));
    let peak_reads = Arc::new(AtomicUsize::new(0));
    let active_writes = Arc::new(AtomicUsize::new(0));
    let overlap_detected = Arc::new(AtomicUsize::new(0));
    let events = Arc::new(Mutex::new(Vec::new()));

    let mut reg = ToolRegistry::new();
    reg.register(SlowReadTool {
        delay: Duration::from_millis(25),
        active: Arc::clone(&active_reads),
        peak: Arc::clone(&peak_reads),
        order: Arc::clone(&events),
    });
    reg.register(SerialMutateTool {
        active_reads: Arc::clone(&active_reads),
        active_writes: Arc::clone(&active_writes),
        overlap_detected: Arc::clone(&overlap_detected),
        events: Arc::clone(&events),
    });

    let calls = vec![
        ToolCall {
            id: "r0".into(),
            name: "read_file".into(),
            arguments: r#"{"id":"r0"}"#.into(),
            thought_signature: None,
        },
        ToolCall {
            id: "r1".into(),
            name: "read_file".into(),
            arguments: r#"{"id":"r1"}"#.into(),
            thought_signature: None,
        },
        ToolCall {
            id: "w1".into(),
            name: "write_file".into(),
            arguments: r#"{"id":"w1"}"#.into(),
            thought_signature: None,
        },
        ToolCall {
            id: "w2".into(),
            name: "write_file".into(),
            arguments: r#"{"id":"w2"}"#.into(),
            thought_signature: None,
        },
        ToolCall {
            id: "r2".into(),
            name: "read_file".into(),
            arguments: r#"{"id":"r2"}"#.into(),
            thought_signature: None,
        },
        ToolCall {
            id: "r3".into(),
            name: "read_file".into(),
            arguments: r#"{"id":"r3"}"#.into(),
            thought_signature: None,
        },
    ];
    let model = ScriptedModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: calls,
            usage: Usage::reported(20, 10),
        }),
        Ok(Response {
            text: Some("done".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(30, 5),
        }),
    ]);

    let res = run_agent_loop(
        Profile::Build,
        &model,
        &reg,
        "mixed batch",
        &LoopLimits::default(),
    )
    .expect("run");
    assert_eq!(res.exit_reason, ExitReason::Completed);
    assert_eq!(overlap_detected.load(Ordering::SeqCst), 0);

    let ev = events.lock().unwrap();
    let w1_pos = ev.iter().position(|e| e == "write:w1").unwrap();
    let w2_pos = ev.iter().position(|e| e == "write:w2").unwrap();
    assert!(w1_pos < w2_pos, "writes must stay strictly ordered: {ev:?}");
    for r in ["r0", "r1"] {
        assert!(ev.iter().position(|e| e == r).unwrap() < w1_pos, "{ev:?}");
    }
    for r in ["r2", "r3"] {
        assert!(ev.iter().position(|e| e == r).unwrap() > w2_pos, "{ev:?}");
    }

    // Also verify real Build workspace batch preserves post-edit freshness & permissions.
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "before\n").unwrap();
    let real_tools = registry_with_context(MutationContext::new(
        dir.path().to_path_buf(),
        "dc009-real".into(),
        ApprovalPrompt::new(
            std::io::Cursor::new(Vec::<u8>::new()),
            Vec::<u8>::new(),
            false,
            true,
        ),
    ));
    let real_model = ScriptedModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: vec![
                ToolCall {
                    id: "1".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"a.txt"}"#.into(),
                    thought_signature: None,
                },
                ToolCall {
                    id: "2".into(),
                    name: "declare_scope".into(),
                    arguments: r#"{"files":["a.txt"],"reason":"update"}"#.into(),
                    thought_signature: None,
                },
                ToolCall {
                    id: "3".into(),
                    name: "edit_file".into(),
                    arguments: r#"{"path":"a.txt","old_string":"before","new_string":"after"}"#
                        .into(),
                    thought_signature: None,
                },
                ToolCall {
                    id: "4".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"a.txt"}"#.into(),
                    thought_signature: None,
                },
            ],
            usage: Usage::reported(10, 5),
        }),
        Ok(Response {
            text: Some("done".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(10, 5),
        }),
    ]);
    let real_res = run_agent_with_config(
        Profile::Build,
        &real_model,
        &real_tools,
        "edit then read",
        &LoopLimits::default(),
        dir.path(),
        &Config::default(),
    )
    .unwrap();
    let msg4 = real_res
        .messages
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("4"))
        .unwrap();
    assert!(
        msg4.content.contains("after"),
        "post-edit read must see 'after': {}",
        msg4.content
    );
}

#[test]
fn cancellation_aborts_remaining_parallel_read_batch() {
    struct CancellingReadTool {
        cancel: CancelToken,
        ran: Arc<AtomicUsize>,
    }
    impl Tool for CancellingReadTool {
        fn name(&self) -> &str {
            "read_file"
        }
        fn description(&self) -> &str {
            "cancels on first"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type":"object"})
        }
        fn is_read_only(&self) -> bool {
            true
        }
        fn execute(&self, _args: &str) -> Result<String, String> {
            self.ran.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            self.cancel.cancel();
            Ok("ok".into())
        }
    }

    let cancel = CancelToken::new();
    let ran = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::new();
    reg.register(CancellingReadTool {
        cancel: cancel.clone(),
        ran: Arc::clone(&ran),
    });

    let calls: Vec<ToolCall> = (0..12)
        .map(|i| ToolCall {
            id: format!("c{i}"),
            name: "read_file".into(),
            arguments: format!(r#"{{"n":{i}}}"#),
            thought_signature: None,
        })
        .collect();
    let model = ScriptedModel::new(vec![Ok(Response {
        text: None,
        tool_calls: calls,
        usage: Usage::default(),
    })]);
    let limits = LoopLimits {
        cancel: Some(cancel),
        ..Default::default()
    };
    let res = run_agent_loop(Profile::Ask, &model, &reg, "cancel", &limits).unwrap();
    assert_eq!(res.exit_reason, ExitReason::Cancelled);
    assert!(
        ran.load(Ordering::SeqCst) < 12,
        "cancellation must prevent remaining queued reads from running"
    );
}

#[test]
fn tool_timeout_marks_slow_read_as_error_and_continues_safely() {
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut reg = ToolRegistry::new();
    reg.register(SlowReadTool {
        delay: Duration::from_millis(40),
        active,
        peak,
        order,
    });
    let model = ScriptedModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: vec![
                ToolCall {
                    id: "t1".into(),
                    name: "read_file".into(),
                    arguments: r#"{"id":"a"}"#.into(),
                    thought_signature: None,
                },
                ToolCall {
                    id: "t2".into(),
                    name: "read_file".into(),
                    arguments: r#"{"id":"b"}"#.into(),
                    thought_signature: None,
                },
            ],
            usage: Usage::default(),
        }),
        Ok(Response {
            text: Some("recovered".into()),
            tool_calls: Vec::new(),
            usage: Usage::default(),
        }),
    ]);
    let limits = LoopLimits {
        tool_timeout: Some(Duration::from_millis(10)),
        ..Default::default()
    };
    let res = run_agent_loop(Profile::Ask, &model, &reg, "timeout probe", &limits).unwrap();
    assert_eq!(res.exit_reason, ExitReason::Completed);
    for id in ["t1", "t2"] {
        let msg = res
            .messages
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some(id))
            .unwrap();
        assert!(msg.content.contains("timed out"), "{id}: {}", msg.content);
    }
}
