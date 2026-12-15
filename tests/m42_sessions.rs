use devcode::agent::{Message, ModelError, Response, Role, Usage};
use devcode::conversation;
use devcode::{Config, Profile, Session};

fn session(root: &std::path::Path) -> Session {
    Session::new(
        root.to_path_buf(),
        Config::default(),
        Profile::Ask,
        Box::new(devcode::agent::ScriptedModel::new(vec![Ok(Response {
            text: Some("answer".into()),
            tool_calls: Vec::new(),
            usage: Usage::default(),
        })])),
        devcode::tools::registry(root.to_path_buf(), false),
    )
}

#[test]
fn resume_restores_outcomes_by_occurrence_when_tool_ids_repeat() {
    use devcode::agent::ToolCall;
    let dir = tempfile::tempdir().unwrap();
    let read_then_answer = || {
        [
            Ok(Response {
                text: Some("reading".into()),
                tool_calls: vec![ToolCall {
                    id: "same-id".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"missing.txt"}"#.into(),
                    thought_signature: None,
                }],
                usage: Usage::default(),
            }),
            Ok(Response {
                text: Some("done".into()),
                tool_calls: Vec::new(),
                usage: Usage::default(),
            }),
        ]
    };
    let mut writer = Session::new(
        dir.path().to_path_buf(),
        Config::default(),
        Profile::Ask,
        Box::new(devcode::agent::ScriptedModel::new(
            read_then_answer()
                .into_iter()
                .chain(read_then_answer())
                .collect(),
        )),
        devcode::tools::registry(dir.path().to_path_buf(), false),
    );
    writer.prompt("first").unwrap();
    writer.prompt("second").unwrap();
    let id = writer.conversations()[0].id.clone();
    let mut resumed = session(dir.path());
    resumed.resume(&id).unwrap();
    let results = resumed.resume_tool_results();
    assert_eq!(results.len(), 2);
    assert!(results
        .iter()
        .all(|result| result.name == "read_file" && !result.ok));
    assert!(results[0].preview.contains("missing.txt"));
}

#[test]
fn legacy_resume_pads_missing_results_before_new_tool_calls() {
    use devcode::agent::ToolCall;
    let dir = tempfile::tempdir().unwrap();
    let id = devcode::conversation::new_id();
    conversation::save(
        dir.path(),
        &id,
        "legacy",
        &[
            Message::assistant(
                "old",
                vec![ToolCall {
                    id: "same".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"missing.txt"}"#.into(),
                    thought_signature: None,
                }],
            ),
            Message::tool("Error: old read failed", "same"),
        ],
    )
    .unwrap();
    let responses = vec![
        Ok(Response {
            text: Some("reading".into()),
            tool_calls: vec![ToolCall {
                id: "same".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"missing.txt"}"#.into(),
                thought_signature: None,
            }],
            usage: Usage::default(),
        }),
        Ok(Response {
            text: Some("done".into()),
            tool_calls: Vec::new(),
            usage: Usage::default(),
        }),
    ];
    let mut resumed = Session::new(
        dir.path().to_path_buf(),
        Config::default(),
        Profile::Ask,
        Box::new(devcode::agent::ScriptedModel::new(responses)),
        devcode::tools::registry(dir.path().to_path_buf(), false),
    );
    resumed.resume(&id).unwrap();
    assert_eq!(resumed.resume_tool_results().len(), 1);
    assert!(!resumed.resume_tool_results()[0].ok);
    resumed.prompt("continue").unwrap();
    let mut again = session(dir.path());
    again.resume(&id).unwrap();
    let results = again.resume_tool_results();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.name == "read_file" && !r.ok));
}

#[test]
fn legacy_success_text_mentioning_error_is_not_marked_failed() {
    use devcode::agent::ToolCall;
    let dir = tempfile::tempdir().unwrap();
    let id = devcode::conversation::new_id();
    conversation::save(
        dir.path(),
        &id,
        "legacy",
        &[
            Message::assistant(
                "read",
                vec![ToolCall {
                    id: "read".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"src/lib.rs"}"#.into(),
                    thought_signature: None,
                }],
            ),
            Message::tool(
                "Error handling in this module returns a typed result.",
                "read",
            ),
        ],
    )
    .unwrap();
    let mut resumed = session(dir.path());
    resumed.resume(&id).unwrap();
    assert!(resumed.resume_tool_results()[0].ok);
}

#[test]
fn failed_turn_does_not_attach_its_partial_tool_result_to_old_messages() {
    use devcode::agent::ToolCall;
    let dir = tempfile::tempdir().unwrap();
    let responses = vec![
        Ok(Response {
            text: Some("reading".into()),
            tool_calls: vec![ToolCall {
                id: "new".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"missing.txt"}"#.into(),
                thought_signature: None,
            }],
            usage: Usage::default(),
        }),
        Err(ModelError::Other("stop".into())),
    ];
    let mut current = Session::new(
        dir.path().to_path_buf(),
        Config::default(),
        Profile::Ask,
        Box::new(devcode::agent::ScriptedModel::new(responses)),
        devcode::tools::registry(dir.path().to_path_buf(), false),
    );
    assert!(current.prompt("failing turn").is_err());
    let id = current.conversations()[0].id.clone();
    let mut resumed = session(dir.path());
    resumed.resume(&id).unwrap();
    assert!(resumed.resume_tool_results().is_empty());
}

#[test]
fn save_load_preserves_tool_outcomes_separately_from_model_messages() {
    let dir = tempfile::tempdir().unwrap();
    let id = conversation::new_id();
    let messages = vec![
        Message::user("task"),
        Message {
            role: Role::Assistant,
            content: "".into(),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        },
    ];
    let results = vec![conversation::SavedToolResult {
        name: "edit_file".into(),
        ok: true,
        preview: "edited".into(),
        diff: Some("-old\n+new\n".into()),
    }];
    conversation::save_with_metadata(
        dir.path(),
        &id,
        "task",
        &messages,
        &Default::default(),
        &results,
    )
    .unwrap();
    let (_, _, loaded_messages, _, loaded_results) =
        conversation::load_with_metadata(dir.path(), &id).unwrap();
    assert_eq!(loaded_messages, messages);
    assert_eq!(loaded_results, results);
}

#[test]
fn old_conversation_without_metadata_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    let id = conversation::new_id();
    conversation::save(dir.path(), &id, "old", &[Message::user("hello")]).unwrap();
    assert!(conversation::load_with_metadata(dir.path(), &id)
        .unwrap()
        .4
        .is_empty());
}

#[test]
fn fork_copies_session_without_replacing_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut original = session(dir.path());
    original.prompt("hello").unwrap();
    let source = conversation::list(dir.path()).remove(0);
    let mut resumed = session(dir.path());
    resumed.resume(&source.id).unwrap();
    let fork_id = resumed.fork("").unwrap();
    assert_ne!(fork_id, source.id);
    assert_eq!(
        conversation::load(dir.path(), &source.id).unwrap().2,
        conversation::load(dir.path(), &fork_id).unwrap().2
    );
    assert_eq!(conversation::list(dir.path()).len(), 2);
}

#[test]
fn export_never_overwrites_existing_or_state_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(dir.path());
    s.prompt("hello").unwrap();
    let existing = dir.path().join("keep.md");
    std::fs::write(&existing, "keep").unwrap();
    assert!(s.export(&existing).is_err());
    assert_eq!(std::fs::read_to_string(existing).unwrap(), "keep");
    let sensitive = conversation::archive_path(dir.path(), "sensitive");
    std::fs::create_dir_all(sensitive.parent().unwrap()).unwrap();
    assert!(s.export(&sensitive).is_err());
    assert!(s.export(&dir.path().join(".env.new")).is_err());
    let exported = dir.path().join("conversation.md");
    s.export(&exported).unwrap();
    assert!(std::fs::read_to_string(exported).unwrap().contains("hello"));
    s.export(std::path::Path::new("transcript with spaces.md"))
        .unwrap();
    assert!(dir.path().join("transcript with spaces.md").exists());
}

#[test]
fn export_rejects_worktree_gitdir_and_common_dir_paths() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("worktree");
    let git_common = base.path().join("repo.git");
    let git_dir = git_common.join("worktrees/wt");
    std::fs::create_dir_all(git_dir.join("new")).unwrap();
    std::fs::create_dir_all(git_common.join("objects")).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join(".git"), "gitdir: ../repo.git/worktrees/wt\n").unwrap();
    std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();
    let s = session(&root);
    assert!(s.export(&git_dir.join("new/transcript.md")).is_err());
    assert!(s.export(&git_common.join("objects/transcript.md")).is_err());
}

#[test]
fn corrupt_sessions_are_reported_without_deleting_them() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = devcode::state::dir(dir.path()).join("conversations");
    std::fs::create_dir_all(&sessions).unwrap();
    let bad = sessions.join("broken.json");
    std::fs::write(&bad, b"{").unwrap();
    let diagnostics = conversation::diagnostics(dir.path());
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].0, bad);
    assert!(diagnostics[0].1.contains("EOF") || !diagnostics[0].1.is_empty());
    assert_eq!(std::fs::read(bad).unwrap(), b"{");
}

#[test]
fn corrupt_archive_is_reported_and_preserved_on_resume_and_compact() {
    let dir = tempfile::tempdir().unwrap();
    let id = conversation::new_id();
    conversation::save(dir.path(), &id, "saved", &[Message::user("hello")]).unwrap();
    let archive = conversation::archive_path(dir.path(), &id);
    std::fs::create_dir_all(archive.parent().unwrap()).unwrap();
    std::fs::write(&archive, b"{broken archive").unwrap();

    let mut resumed = session(dir.path());
    let error = resumed.resume(&id).unwrap_err().to_string();
    assert!(error.contains(&archive.display().to_string()));
    assert_eq!(std::fs::read(&archive).unwrap(), b"{broken archive");
    assert!(conversation::diagnostics(dir.path())
        .iter()
        .any(|(path, _)| path == &archive));

    assert!(resumed.fork(&id).is_err());
    assert_eq!(conversation::list(dir.path()).len(), 1);

    // A valid resume before later corruption still cannot compact over the damaged archive.
    std::fs::remove_file(&archive).unwrap();
    resumed.resume(&id).unwrap();
    std::fs::write(&archive, b"{broken again").unwrap();
    assert!(resumed.compact().is_err());
    assert_eq!(std::fs::read(&archive).unwrap(), b"{broken again");
    resumed.prompt("continue").unwrap();
    assert_eq!(std::fs::read(&archive).unwrap(), b"{broken again");
}

#[test]
fn mismatched_saved_id_cannot_redirect_resume_or_fork() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    conversation::save(root, "original", "hello", &[Message::user("hello")]).unwrap();
    let records = devcode::state::dir(root).join("conversations");
    std::fs::copy(records.join("original.json"), records.join("other.json")).unwrap();
    let mut active = session(root);
    assert!(active.resume("other").is_err());
    assert!(active.fork("other").is_err());
    assert_eq!(conversation::list(root).len(), 1);
    assert_eq!(conversation::diagnostics(root).len(), 1);
    assert!(active.resume("original").is_ok());
}

#[test]
fn fork_preserves_archived_history_across_new_turn_and_resume() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    conversation::save(root, "source", "short", &[Message::user("summary")]).unwrap();
    let full = vec![Message::user("prior"), Message::assistant("answer", vec![])];
    conversation::save_archive(root, "source", &full).unwrap();
    let mut active = session(root);
    let id = active.fork("source").unwrap();
    assert_eq!(active.full_history(), full);
    active.prompt("next").unwrap();
    let mut reopened = session(root);
    reopened.resume(&id).unwrap();
    assert_eq!(reopened.full_history()[0].content, "prior");
    assert!(reopened.full_history().iter().any(|m| m.content == "next"));
    assert_eq!(conversation::load_archive(root, "source").unwrap(), full);
}

#[test]
fn rewind_restores_conversation_and_manifest_files_and_supports_branching() {
    use devcode::agent::{Response, ScriptedModel, ToolCall, Usage};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("note.txt"), "v0\n").unwrap();
    let prompt = devcode::approval::ApprovalPrompt::new(std::io::empty(), Vec::new(), false, true);
    let tools = devcode::tools::registry_with_context(devcode::tools::MutationContext::new(
        root.to_path_buf(),
        devcode::tools::new_session_id(),
        prompt,
    ));
    tools
        .execute(&ToolCall {
            id: "scope1".into(),
            thought_signature: None,
            name: "declare_scope".into(),
            arguments: serde_json::json!({"files": ["note.txt"], "reason": "test"}).to_string(),
        })
        .unwrap();
    let model = ScriptedModel::new(vec![
        Ok(Response {
            text: Some("first ok".into()),
            tool_calls: vec![],
            usage: Usage::default(),
        }),
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                thought_signature: None,
                name: "edit_file".into(),
                arguments: serde_json::json!({
                    "path": "note.txt",
                    "old_string": "v0",
                    "new_string": "v1"
                })
                .to_string(),
            }],
            usage: Usage::default(),
        }),
        Ok(Response {
            text: Some("edited".into()),
            tool_calls: vec![],
            usage: Usage::default(),
        }),
    ]);
    let mut s = devcode::Session::new(
        root.to_path_buf(),
        devcode::Config::default(),
        devcode::Profile::Build,
        Box::new(model),
        tools,
    );
    s.prompt("first question").unwrap();
    let points_after_t1 = s.rewind_points();
    assert_eq!(points_after_t1.len(), 1);
    assert!(!points_after_t1[0].has_file_edits);

    s.prompt("change note").unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("note.txt")).unwrap(),
        "v1\n"
    );

    let points = s.rewind_points();
    assert_eq!(points.len(), 2);
    assert!(points[0].has_file_edits);
    assert!(points[1].has_file_edits);

    // Fork at turn 2 keeps original conversation intact and opens a child branch in /tree.
    let fork_out = s.rewind_to(2, devcode::RewindMode::Fork).unwrap();
    assert_eq!(fork_out.prompt, "change note");
    assert!(fork_out.forked_id.is_some());
    assert_eq!(s.full_history().len(), 2);
    let tree = s.conversation_tree();
    assert!(tree.len() >= 2, "{tree:?}");

    // Rewind + restore files rolls back note.txt to v0 via step manifest.
    s.resume(&tree[0].1).unwrap();
    // Re-run a fresh edit to test ConversationAndFiles directly on active session.
    std::fs::write(root.join("note.txt"), "v0\n").unwrap();
    let prompt2 = devcode::approval::ApprovalPrompt::new(std::io::empty(), Vec::new(), false, true);
    let tools2 = devcode::tools::registry_with_context(devcode::tools::MutationContext::new(
        root.to_path_buf(),
        devcode::tools::new_session_id(),
        prompt2,
    ));
    tools2
        .execute(&ToolCall {
            id: "scope2".into(),
            thought_signature: None,
            name: "declare_scope".into(),
            arguments: serde_json::json!({"files": ["note.txt"], "reason": "test"}).to_string(),
        })
        .unwrap();
    let model2 = ScriptedModel::new(vec![
        Ok(Response {
            text: Some("ok".into()),
            tool_calls: vec![],
            usage: Usage::default(),
        }),
        Ok(Response {
            text: None,
            tool_calls: vec![ToolCall {
                id: "c2".into(),
                thought_signature: None,
                name: "edit_file".into(),
                arguments: serde_json::json!({
                    "path": "note.txt",
                    "old_string": "v0",
                    "new_string": "v2"
                })
                .to_string(),
            }],
            usage: Usage::default(),
        }),
        Ok(Response {
            text: Some("edited 2".into()),
            tool_calls: vec![],
            usage: Usage::default(),
        }),
    ]);
    let mut s2 = devcode::Session::new(
        root.to_path_buf(),
        devcode::Config::default(),
        devcode::Profile::Build,
        Box::new(model2),
        tools2,
    );
    s2.prompt("p1").unwrap();
    s2.prompt("p2").unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("note.txt")).unwrap(),
        "v2\n"
    );
    let rewound = s2
        .rewind_to(2, devcode::RewindMode::ConversationAndFiles)
        .unwrap();
    assert_eq!(rewound.prompt, "p2");
    assert_eq!(rewound.rolled_back_files, 1);
    assert_eq!(
        std::fs::read_to_string(root.join("note.txt")).unwrap(),
        "v0\n"
    );
    assert_eq!(s2.full_history().len(), 2);
}
