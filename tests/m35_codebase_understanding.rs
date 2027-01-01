use std::collections::VecDeque;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use devcode::agent::{
    run_agent_with_config, LoopLimits, Model, ModelError, Request, Response, ScriptedModel, Tool,
    ToolCall, Usage,
};
use devcode::approval::ApprovalPrompt;
use devcode::config::Config;
use devcode::profile::Profile;
use devcode::tools::grep::grep_search;
use devcode::tools::{registry_with_context, GrepTool, MutationContext, TOOL_OUTPUT_CAP};

struct InspectModel {
    seen: Arc<Mutex<Vec<Request>>>,
    replies: Mutex<VecDeque<Result<Response, ModelError>>>,
}

impl InspectModel {
    fn new(replies: Vec<Result<Response, ModelError>>) -> (Self, Arc<Mutex<Vec<Request>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                seen: Arc::clone(&seen),
                replies: Mutex::new(VecDeque::from(replies)),
            },
            seen,
        )
    }
}

impl Model for InspectModel {
    fn complete(&self, req: &Request) -> Result<Response, ModelError> {
        self.seen.lock().unwrap().push(req.clone());
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(ModelError::EmptyScript))
    }
}

#[test]
fn grep_ranks_source_definitions_above_test_and_comment_noise() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("tests/fixtures")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();

    for i in 0..60 {
        fs::write(
            root.join(format!("tests/fixtures/aa_{i:02}.rs")),
            format!("// fixture {i}\nfn test_case_{i}() {{ process_payment(); }}\n"),
        )
        .unwrap();
    }
    fs::write(
        root.join("src/billing.rs"),
        "pub fn process_payment(amount: u64) -> bool {\n    amount > 0\n}\n",
    )
    .unwrap();

    let ranked = grep_search(root, "process_payment", None, Some(5)).unwrap();
    let first_line = ranked.lines().next().unwrap_or("");
    assert!(
        first_line.contains("src/billing.rs:1:"),
        "expected definition in src/billing.rs first, got:\n{ranked}"
    );
}

#[test]
fn symbol_lookup_and_dependency_discovery_find_defs_and_importers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();

    fs::write(
        root.join("src/tax.rs"),
        "pub fn calc_tax(v: u64) -> u64 { v / 10 }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/billing.rs"),
        "use crate::tax::calc_tax;\nmod ledger;\npub struct Invoice { pub total: u64 }\npub fn bill(v: u64) -> Invoice { Invoice { total: v + calc_tax(v) } }\n",
    )
    .unwrap();
    fs::write(root.join("src/ledger.rs"), "pub fn record() {}\n").unwrap();
    fs::write(
        root.join("src/api.rs"),
        "use crate::billing::{bill, Invoice};\npub fn handle() -> Invoice { bill(100) }\n",
    )
    .unwrap();

    let tool = GrepTool {
        root: root.to_path_buf(),
    };
    let sym = tool
        .execute(r#"{"pattern":"Invoice","mode":"symbol","max_results":10}"#)
        .unwrap();
    let first_line = sym.lines().next().unwrap_or("");
    assert!(
        first_line.contains("src/billing.rs:3:") && first_line.contains("pub struct Invoice"),
        "symbol lookup must rank definition first:\n{sym}"
    );

    let deps = tool
        .execute(r#"{"pattern":"","path":"src/billing.rs","mode":"deps"}"#)
        .unwrap();
    assert!(
        deps.contains("src/tax.rs") || deps.contains("crate::tax::calc_tax"),
        "{deps}"
    );
    assert!(
        deps.contains("src/ledger.rs") || deps.contains("ledger"),
        "{deps}"
    );
    assert!(
        deps.contains("src/api.rs"),
        "reverse importer missing:\n{deps}"
    );

    fs::write(root.join("src/lib.rs"), "pub mod billing;\n").unwrap();
    let deps = tool
        .execute(r#"{"pattern":"","path":"src/billing.rs","mode":"deps"}"#)
        .unwrap();
    assert!(
        deps.contains("src/lib.rs:1: pub mod billing;"),
        "public module declaration missing:\n{deps}"
    );

    // Without `path`, the pattern names the file; it is not the word to search for.
    let by_pattern = tool
        .execute(r#"{"pattern":"src/billing.rs","mode":"deps"}"#)
        .unwrap();
    assert!(by_pattern.contains("pub mod billing;"), "{by_pattern}");

    let tool_sym = tool
        .execute(r#"{"pattern":"Invoice","mode":"symbol"}"#)
        .unwrap();
    assert!(tool_sym.contains("src/billing.rs:3:"));
    let tool_deps = tool
        .execute(r#"{"pattern":"billing","path":"src/billing.rs","mode":"deps"}"#)
        .unwrap();
    assert!(tool_deps.contains("src/api.rs"));
    assert!(tool
        .execute(r#"{"pattern":"billing","path":"../escape","mode":"deps"}"#)
        .is_err());
}

#[test]
fn overlapping_reads_dedup_when_unchanged_and_invalidate_on_external_or_edit_change() {
    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("lib.rs");
    let mut initial = String::new();
    for i in 1..=120 {
        initial.push_str(&format!("pub fn f_{i:03}() -> usize {{ {i} }}\n"));
    }
    fs::write(&file_path, &initial).unwrap();

    let tools = registry_with_context(MutationContext::new(
        dir.path().to_path_buf(),
        "dc008-dedup".into(),
        ApprovalPrompt::new(
            std::io::Cursor::new(Vec::<u8>::new()),
            Vec::<u8>::new(),
            false,
            true,
        ),
    ));

    let (model, seen) = InspectModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "r1".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"lib.rs","start_line":1,"end_line":120}"#.into(),
                thought_signature: None,
            }],
            usage: Usage::reported(100, 10),
        }),
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "r2".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"lib.rs","start_line":20,"end_line":80}"#.into(),
                thought_signature: None,
            }],
            usage: Usage::reported(120, 10),
        }),
        Ok(Response {
            text: Some("done".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(130, 10),
        }),
    ]);

    let limits = LoopLimits {
        stream: false,
        ..Default::default()
    };
    let res = run_agent_with_config(
        Profile::Ask,
        &model,
        &tools,
        "read lib.rs",
        &limits,
        dir.path(),
        &Config::default(),
    )
    .expect("run");
    assert_eq!(res.steps, 3);
    let r2_msg = res
        .messages
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("r2"))
        .unwrap();
    assert!(
        r2_msg
            .content
            .contains("unchanged since earlier active read")
            && r2_msg.content.len() < 300,
        "overlapping unchanged read must deduplicate, got: {}",
        r2_msg.content
    );
    drop(seen);

    struct ExternalMutateModel {
        file: std::path::PathBuf,
        step: Mutex<usize>,
    }
    impl Model for ExternalMutateModel {
        fn complete(&self, _req: &Request) -> Result<Response, ModelError> {
            let mut s = self.step.lock().unwrap();
            *s += 1;
            match *s {
                1 => Ok(Response {
                    text: None,
                    tool_calls: vec![ToolCall {
                        id: "e1".into(),
                        name: "read_file".into(),
                        arguments: r#"{"path":"lib.rs","start_line":1,"end_line":20}"#.into(),
                        thought_signature: None,
                    }],
                    usage: Usage::reported(10, 5),
                }),
                2 => {
                    fs::write(&self.file, "pub fn branch_switched_symbol() -> u8 { 42 }\n")
                        .unwrap();
                    Ok(Response {
                        text: None,
                        tool_calls: vec![ToolCall {
                            id: "e2".into(),
                            name: "read_file".into(),
                            arguments: r#"{"path":"lib.rs","start_line":1,"end_line":20}"#.into(),
                            thought_signature: None,
                        }],
                        usage: Usage::reported(20, 5),
                    })
                }
                _ => Ok(Response {
                    text: Some("saw new content".into()),
                    tool_calls: Vec::new(),
                    usage: Usage::reported(30, 5),
                }),
            }
        }
    }

    let ext = ExternalMutateModel {
        file: file_path,
        step: Mutex::new(0),
    };
    let res2 = run_agent_with_config(
        Profile::Ask,
        &ext,
        &tools,
        "re-read after external edit",
        &limits,
        dir.path(),
        &Config::default(),
    )
    .expect("run 2");
    let e2_msg = res2
        .messages
        .iter()
        .find(|m| m.tool_call_id.as_deref() == Some("e2"))
        .unwrap();
    assert!(
        e2_msg.content.contains("branch_switched_symbol"),
        "external file change must invalidate prior read cache, got: {}",
        e2_msg.content
    );
}

#[test]
fn multi_call_turn_enforces_prd_nfr4_tool_context_budget_and_warm_latency() {
    const {
        assert!(TOOL_OUTPUT_CAP <= 18_000);
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    for i in 0..1200 {
        let body = if i == 600 {
            "pub fn target_needle_fn() -> u32 { 7 }\n".to_owned()
        } else {
            format!("pub fn helper_{i:04}() -> u32 {{ {i} }}\n")
        };
        fs::write(root.join(format!("src/m_{i:04}.rs")), body).unwrap();
    }
    let _ = grep_search(root, "target_needle_fn", None, Some(20)).unwrap();
    let start = Instant::now();
    let res = grep_search(root, "target_needle_fn", None, Some(20)).unwrap();
    let elapsed = start.elapsed();
    assert!(res.contains("src/m_0600.rs:1:"));
    assert!(
        elapsed.as_millis() <= 150,
        "NFR warm grep latency exceeded 150ms: {elapsed:?}"
    );

    // 3 files * 10 KB exceeds the 18 KB NFR-4 turn budget; tokens must stay <= 6,000.
    let big_chunk = "a".repeat(10_000);
    for name in ["f1.txt", "f2.txt", "f3.txt"] {
        fs::write(root.join(name), &big_chunk).unwrap();
    }
    let tools = registry_with_context(MutationContext::new(
        root.to_path_buf(),
        "dc008-nfr4".into(),
        ApprovalPrompt::new(
            std::io::Cursor::new(Vec::<u8>::new()),
            Vec::<u8>::new(),
            false,
            true,
        ),
    ));
    let model = ScriptedModel::new(vec![
        Ok(Response {
            text: None,
            tool_calls: vec![
                ToolCall {
                    id: "t1".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"f1.txt"}"#.into(),
                    thought_signature: None,
                },
                ToolCall {
                    id: "t2".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"f2.txt"}"#.into(),
                    thought_signature: None,
                },
                ToolCall {
                    id: "t3".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"f3.txt"}"#.into(),
                    thought_signature: None,
                },
            ],
            usage: Usage::reported(100, 20),
        }),
        Ok(Response {
            text: Some("done".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(200, 10),
        }),
    ]);
    let res = run_agent_with_config(
        Profile::Ask,
        &model,
        &tools,
        "read three files",
        &LoopLimits::default(),
        root,
        &Config::default(),
    )
    .unwrap();
    let turn_tool_tokens: u64 = res
        .messages
        .iter()
        .filter(|m| m.tool_call_id.is_some())
        .map(|m| devcode::discipline::compaction::estimate_tokens(&m.content))
        .sum();
    assert!(
        turn_tool_tokens <= 6_000,
        "NFR-4 per-turn tool context exceeded 6,000 tokens: {turn_tool_tokens}"
    );
}

#[test]
fn reread_of_an_aged_file_returns_its_content_again() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        let body: String = (1..=80)
            .map(|i| format!("pub fn {name}_{i:03}() -> usize {{ {i} }}\n"))
            .collect();
        fs::write(dir.path().join(format!("{name}.rs")), body).unwrap();
    }
    let tools = registry_with_context(MutationContext::new(
        dir.path().to_path_buf(),
        "aged-reread".into(),
        ApprovalPrompt::new(
            std::io::Cursor::new(Vec::<u8>::new()),
            Vec::<u8>::new(),
            false,
            true,
        ),
    ));
    let read = |id: &str, name: &str| ToolCall {
        id: id.into(),
        name: "read_file".into(),
        arguments: format!(r#"{{"path":"{name}.rs"}}"#),
        thought_signature: None,
    };
    let turn = |calls: Vec<ToolCall>| {
        Ok(Response {
            text: None,
            tool_calls: calls,
            usage: Usage::reported(10, 5),
        })
    };
    let (model, seen) = InspectModel::new(vec![
        turn(vec![read("r1", "a")]),
        turn(vec![read("r2", "b")]),
        turn(vec![read("r3", "c")]),
        turn(vec![read("r4", "a")]),
        // The first call of this batch leaves "a" recent, but the later calls age it.
        turn(vec![read("r5", "a"), read("r6", "b"), read("r7", "c")]),
        Ok(Response {
            text: Some("done".into()),
            tool_calls: Vec::new(),
            usage: Usage::reported(10, 5),
        }),
    ]);
    run_agent_with_config(
        Profile::Ask,
        &model,
        &tools,
        "read the files",
        &LoopLimits {
            stream: false,
            ..Default::default()
        },
        dir.path(),
        &Config::default(),
    )
    .expect("run");

    let seen = seen.lock().unwrap();
    let content = |request: usize, id: &str| {
        seen[request]
            .messages
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some(id))
            .unwrap()
            .content
            .clone()
    };
    assert!(content(3, "r1").starts_with("[aged "));
    assert!(
        content(4, "r4").contains("pub fn a_080()"),
        "an aged read must be readable again, got: {}",
        content(4, "r4")
    );
    for (id, marker) in [("r6", "pub fn b_080()"), ("r7", "pub fn c_080()")] {
        assert!(content(5, id).contains(marker), "{}", content(5, id));
    }
    assert!(!content(5, "r5").contains("reuse prior context"));
}
