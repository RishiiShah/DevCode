use devcode::agent::{Message, ModelError, Response, Role, Usage};
use devcode::agent::{ScriptedModel, ToolCall};
use devcode::conversation;
use devcode::discipline::TaskItem;
use devcode::{Config, Profile, RewindMode, Session};

fn scripted(root: &std::path::Path, responses: Vec<Result<Response, ModelError>>) -> Session {
    Session::new(
        root.to_path_buf(),
        Config::default(),
        Profile::Ask,
        Box::new(ScriptedModel::new(responses)),
        devcode::tools::registry(root.to_path_buf(), false),
    )
}

fn session(root: &std::path::Path) -> Session {
    scripted(root, vec![reply("answer")])
}

fn read_missing(id: &str) -> ToolCall {
    call(id, "read_file", serde_json::json!({"path": "missing.txt"}))
}

#[test]
fn resume_restores_outcomes_by_occurrence_when_tool_ids_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let mut writer = scripted(
        dir.path(),
        vec![
            calls(vec![read_missing("same-id")]),
            reply("done"),
            calls(vec![read_missing("same-id")]),
            reply("done"),
        ],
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
fn legacy_resume_pads_missing_results_and_reads_error_text_by_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let id = conversation::new_id();
    conversation::save(
        dir.path(),
        &id,
        "legacy",
        &[
            Message::assistant("old", vec![read_missing("same")]),
            Message::tool("Error: old read failed", "same"),
        ],
    )
    .unwrap();
    let mut resumed = scripted(
        dir.path(),
        vec![calls(vec![read_missing("same")]), reply("done")],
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

    let ok_id = conversation::new_id();
    conversation::save(
        dir.path(),
        &ok_id,
        "legacy",
        &[
            Message::assistant(
                "read",
                vec![call(
                    "read",
                    "read_file",
                    serde_json::json!({"path": "src/lib.rs"}),
                )],
            ),
            Message::tool(
                "Error handling in this module returns a typed result.",
                "read",
            ),
        ],
    )
    .unwrap();
    let mut resumed = session(dir.path());
    resumed.resume(&ok_id).unwrap();
    assert!(resumed.resume_tool_results()[0].ok);
}

#[test]
fn failed_turn_does_not_attach_its_partial_tool_result_to_old_messages() {
    let dir = tempfile::tempdir().unwrap();
    let mut current = scripted(
        dir.path(),
        vec![
            calls(vec![read_missing("new")]),
            Err(ModelError::Other("stop".into())),
        ],
    );
    assert!(current.prompt("failing turn").is_err());
    let id = current.conversations()[0].id.clone();
    let mut resumed = session(dir.path());
    resumed.resume(&id).unwrap();
    assert!(resumed.resume_tool_results().is_empty());
}

#[test]
fn save_load_preserves_tool_outcomes_and_loads_old_records() {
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
            from_loop: None,
        },
    ];
    let results = vec![conversation::SavedToolResult {
        name: "edit_file".into(),
        ok: true,
        preview: "edited".into(),
        diff: Some("-old\n+new\n".into()),
    }];
    conversation::save_record(
        dir.path(),
        &conversation::SaveRecord {
            id: &id,
            title: "task",
            messages: &messages,
            tasks: &Default::default(),
            tool_results: &results,
            parent_id: None,
            branched_at_turn: None,
            turn_boundaries: &[],
        },
        false,
    )
    .unwrap();
    let loaded = conversation::load_record(dir.path(), &id).unwrap();
    assert_eq!(loaded.messages, messages);
    assert_eq!(loaded.tool_results, results);

    let old = conversation::new_id();
    conversation::save(dir.path(), &old, "old", &[Message::user("hello")]).unwrap();
    assert!(conversation::load_record(dir.path(), &old)
        .unwrap()
        .tool_results
        .is_empty());
}

#[test]
fn fork_copies_session_and_archived_history_without_replacing_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut original = session(root);
    original.prompt("hello").unwrap();
    let source = conversation::list(root).remove(0);
    let mut resumed = session(root);
    resumed.resume(&source.id).unwrap();
    let fork_id = resumed.fork("").unwrap();
    assert_ne!(fork_id, source.id);
    assert_eq!(
        conversation::load_record(root, &source.id)
            .unwrap()
            .messages,
        conversation::load_record(root, &fork_id).unwrap().messages
    );
    assert_eq!(conversation::list(root).len(), 2);

    conversation::save(root, "source", "short", &[Message::user("summary")]).unwrap();
    let full = vec![Message::user("prior"), Message::assistant("answer", vec![])];
    conversation::save_archive_with_turns(root, "source", &full, &[], &[]).unwrap();
    let mut active = session(root);
    let id = active.fork("source").unwrap();
    assert_eq!(active.full_history(), full);
    active.prompt("next").unwrap();
    let mut reopened = session(root);
    reopened.resume(&id).unwrap();
    assert_eq!(reopened.full_history()[0].content, "prior");
    assert!(reopened.full_history().iter().any(|m| m.content == "next"));
    assert_eq!(
        conversation::load_archive_with_turns(root, "source")
            .unwrap()
            .0,
        full
    );
}

/// Keeps `export` away from the credentials of the user who runs the tests.
fn use_temp_config_dir() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("DEVCODE_CREDENTIALS_STORE", "file");
        std::env::set_var("DEVCODE_CONFIG_DIR", dir.path());
        dir
    })
    .path()
}

#[test]
fn export_redacts_every_configured_and_stored_secret() {
    let config_dir = use_temp_config_dir();
    let entries = [
        ("nim", "stored-key-1"),
        ("gemini:work", "stored-key-1-long"),
    ]
    .map(|(name, key)| (name.to_string(), key.to_string()));
    devcode::credentials::save(config_dir, &entries.into()).unwrap();
    devcode::auth::save_oauth_for(
        config_dir,
        "custom",
        &devcode::auth::StoredOAuth {
            access_token: "oauth-access-1".into(),
            refresh_token: Some("oauth-refresh-1".into()),
            client_secret: Some("oauth-client-1".into()),
            ..Default::default()
        },
    )
    .unwrap();
    std::env::set_var("OPENROUTER_API_KEY", "env-key-1");
    // A placeholder this short would match ordinary text.
    std::env::set_var("OPENAI_API_KEY", "x");
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(dir.path());
    s.prompt("a stored-key-1 b stored-key-1-long c oauth-access-1 d oauth-refresh-1 e oauth-client-1 f env-key-1 g next")
        .unwrap();
    s.export(std::path::Path::new("out.md")).unwrap();
    let text = std::fs::read_to_string(dir.path().join("out.md")).unwrap();
    let r = "[REDACTED]";
    assert!(
        text.contains(&format!("a {r} b {r} c {r} d {r} e {r} f {r} g next")),
        "{text}"
    );
}

#[test]
fn export_never_overwrites_existing_state_or_git_files() {
    use_temp_config_dir();
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("worktree");
    let git_common = base.path().join("repo.git");
    let git_dir = git_common.join("worktrees/wt");
    std::fs::create_dir_all(git_dir.join("new")).unwrap();
    std::fs::create_dir_all(git_common.join("objects")).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join(".git"), "gitdir: ../repo.git/worktrees/wt\n").unwrap();
    std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();
    let mut s = session(&root);
    s.prompt("hello").unwrap();
    assert!(s.export(&git_dir.join("new/transcript.md")).is_err());
    assert!(s.export(&git_common.join("objects/transcript.md")).is_err());
    let existing = root.join("keep.md");
    std::fs::write(&existing, "keep").unwrap();
    assert!(s.export(&existing).is_err());
    assert_eq!(std::fs::read_to_string(existing).unwrap(), "keep");
    let sensitive = conversation::archive_path(&root, "sensitive");
    std::fs::create_dir_all(sensitive.parent().unwrap()).unwrap();
    assert!(s.export(&sensitive).is_err());
    assert!(s.export(&root.join(".env.new")).is_err());
    let exported = root.join("conversation.md");
    s.export(&exported).unwrap();
    assert!(std::fs::read_to_string(exported).unwrap().contains("hello"));
    s.export(std::path::Path::new("transcript with spaces.md"))
        .unwrap();
    assert!(root.join("transcript with spaces.md").exists());
}

#[test]
fn corrupt_or_mismatched_sessions_are_reported_and_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sessions = devcode::state::dir(root).join("conversations");
    std::fs::create_dir_all(&sessions).unwrap();
    let bad = sessions.join("broken.json");
    std::fs::write(&bad, b"{").unwrap();
    let diagnostics = conversation::diagnostics(root);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].0, bad);
    assert_eq!(std::fs::read(&bad).unwrap(), b"{");
    std::fs::remove_file(&bad).unwrap();

    conversation::save(root, "original", "hello", &[Message::user("hello")]).unwrap();
    std::fs::copy(sessions.join("original.json"), sessions.join("other.json")).unwrap();
    let mut active = session(root);
    assert!(active.resume("other").is_err());
    assert!(active.fork("other").is_err());
    assert_eq!(conversation::list(root).len(), 1);
    assert_eq!(conversation::diagnostics(root).len(), 1);
    std::fs::remove_file(sessions.join("other.json")).unwrap();

    let id = "original";
    let archive = conversation::archive_path(root, id);
    std::fs::create_dir_all(archive.parent().unwrap()).unwrap();
    std::fs::write(&archive, b"{broken archive").unwrap();
    let mut resumed = session(root);
    let error = resumed.resume(id).unwrap_err().to_string();
    assert!(error.contains(&archive.display().to_string()));
    assert_eq!(std::fs::read(&archive).unwrap(), b"{broken archive");
    assert!(conversation::diagnostics(root)
        .iter()
        .any(|(path, _)| path == &archive));
    assert!(resumed.fork(id).is_err());
    assert_eq!(conversation::list(root).len(), 1);

    // A valid resume before later corruption still cannot compact over the damaged archive.
    std::fs::remove_file(&archive).unwrap();
    resumed.resume(id).unwrap();
    std::fs::write(&archive, b"{broken again").unwrap();
    assert!(resumed.compact().is_err());
    assert_eq!(std::fs::read(&archive).unwrap(), b"{broken again");
    resumed.prompt("continue").unwrap();
    assert_eq!(std::fs::read(&archive).unwrap(), b"{broken again");
}

fn reply(text: &str) -> Result<Response, ModelError> {
    Ok(Response {
        text: Some(text.into()),
        tool_calls: vec![],
        usage: Usage::default(),
    })
}

fn call(id: &str, name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: id.into(),
        thought_signature: None,
        name: name.into(),
        arguments: args.to_string(),
    }
}

fn edit(id: &str, path: &str, old: &str, new: &str) -> ToolCall {
    call(
        id,
        "edit_file",
        serde_json::json!({"path": path, "old_string": old, "new_string": new}),
    )
}

fn calls(tool_calls: Vec<ToolCall>) -> Result<Response, ModelError> {
    Ok(Response {
        text: None,
        tool_calls,
        usage: Usage::default(),
    })
}

fn read(root: &std::path::Path, name: &str) -> String {
    std::fs::read_to_string(root.join(name)).unwrap()
}

fn task_ids(s: &Session) -> Vec<String> {
    s.tasks().items.into_iter().map(|t| t.id).collect()
}

fn build_session(
    root: &std::path::Path,
    scope_files: &[&str],
    responses: Vec<Result<Response, ModelError>>,
) -> Session {
    let prompt = devcode::approval::ApprovalPrompt::new(std::io::empty(), Vec::new(), false, true);
    let tools = devcode::tools::registry_with_context(devcode::tools::MutationContext::new(
        root.to_path_buf(),
        devcode::tools::new_session_id(),
        prompt,
    ));
    tools
        .execute(&call(
            "scope",
            "declare_scope",
            serde_json::json!({"files": scope_files, "reason": "test"}),
        ))
        .unwrap();
    Session::new(
        root.to_path_buf(),
        Config::default(),
        Profile::Build,
        Box::new(ScriptedModel::new(responses)),
        tools,
    )
}

#[test]
fn resume_then_rewind_aligns_checkpoints_turns_and_tasks() {
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("note.txt"), "v0\n").unwrap();
        let mut s1 = build_session(
            root,
            &["note.txt"],
            vec![
                reply("ok1"),
                calls(vec![call(
                    "task1",
                    "update_tasks",
                    serde_json::json!({"tasks": [{"id": "t1", "title": "first", "status": "completed"}]}),
                )]),
                reply("ok2"),
            ],
        );
        s1.prompt("one").unwrap();
        s1.prompt("two").unwrap();
        let conv_id = s1.conversations()[0].id.clone();

        let mut s2 = build_session(
            root,
            &["note.txt"],
            vec![
                calls(vec![
                    edit("e3", "note.txt", "v0", "v1"),
                    call(
                        "task2",
                        "update_tasks",
                        serde_json::json!({"tasks": [{"id": "t2", "title": "second", "status": "pending", "required": false}]}),
                    ),
                ]),
                reply("ok3"),
                reply("ok4"),
            ],
        );
        s2.resume(&conv_id).unwrap();
        s2.prompt("three").unwrap();
        let mut t3 = TaskItem::new("t3", "manual");
        t3.required = false;
        s2.add_task(t3).unwrap();
        s2.prompt("four").unwrap();
        let pts = s2.rewind_points();
        assert_eq!(pts.len(), 4);
        assert!(pts[2].has_file_edits);
        assert!(!pts[3].has_file_edits, "{pts:?}");

        s2.rewind_to(4, RewindMode::ConversationOnly).unwrap();
        assert_eq!(read(root, "note.txt"), "v1\n");
        assert_eq!(s2.tasks().items.len(), 3);

        let rw = s2.rewind_to(3, RewindMode::ConversationAndFiles).unwrap();
        assert_eq!(rw.rolled_back_files, 1);
        assert_eq!(read(root, "note.txt"), "v0\n");
        assert_eq!(task_ids(&s2), vec!["t1"]);
    }
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut s1 = build_session(
            root,
            &[],
            vec![
                reply("ok1"),
                Err(ModelError::FormatError("bad json".into())),
                reply("ok2"),
                reply("ok3"),
            ],
        );
        s1.prompt("one").unwrap();
        for (id, turn) in [("m1", "two"), ("m2", "three")] {
            let mut task = TaskItem::new(id, "manual");
            task.required = false;
            s1.add_task(task).unwrap();
            s1.prompt(turn).unwrap();
        }

        // The format-error nudge must not become a rewind point after resume.
        let mut s2 = build_session(root, &[], vec![]);
        s2.resume(&s1.conversations()[0].id).unwrap();
        let prompts: Vec<String> = s2.rewind_points().into_iter().map(|p| p.prompt).collect();
        assert_eq!(prompts, vec!["one", "two", "three"]);
        s2.rewind_to(3, RewindMode::ConversationOnly).unwrap();
        assert_eq!(task_ids(&s2), vec!["m1", "m2"]);
        s2.rewind_to(2, RewindMode::ConversationOnly).unwrap();
        assert_eq!(task_ids(&s2), vec!["m1"]);
    }
}

#[test]
fn steering_and_compact_keep_rewind_lineage_and_propagate_archive_errors() {
    {
        use devcode::agent::{ProgressEvent, ProgressSink};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "a0\n").unwrap();
        std::fs::write(root.join("b.txt"), "b0\n").unwrap();
        let mut s = build_session(
            root,
            &["a.txt", "b.txt"],
            vec![
                calls(vec![edit("ea", "a.txt", "a0", "a1")]),
                calls(vec![edit("eb", "b.txt", "b0", "b1")]),
                reply("done"),
            ],
        );
        let steer = s.steer.clone();
        let steered = Arc::new(AtomicBool::new(false));
        s.progress = Some(ProgressSink(Arc::new(move |ev| {
            if matches!(ev, ProgressEvent::ToolResult { .. })
                && !steered.swap(true, Ordering::SeqCst)
            {
                steer.lock().unwrap().push("steer".into());
            }
        })));
        s.prompt("edit a").unwrap();
        let prompts: Vec<String> = s.rewind_points().into_iter().map(|p| p.prompt).collect();
        assert_eq!(prompts, vec!["edit a", "steer"]);

        let rw = s.rewind_to(2, RewindMode::ConversationAndFiles).unwrap();
        assert_eq!(rw.rolled_back_files, 1);
        assert_eq!(read(root, "a.txt"), "a1\n");
        assert_eq!(read(root, "b.txt"), "b0\n");
    }
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("note.txt"), "v0\n").unwrap();
        let mut s = build_session(
            root,
            &["note.txt"],
            vec![
                reply("ok1"),
                calls(vec![edit("e1", "note.txt", "v0", "v1")]),
                reply("ok2"),
            ],
        );
        s.prompt("one").unwrap();
        let parent_id = s.conversations()[0].id.clone();
        s.prompt("two").unwrap();

        let child_id = s.rewind_to(2, RewindMode::Fork).unwrap().forked_id.unwrap();
        s.add_task(TaskItem::new("manual", "keep lineage")).unwrap();
        assert!(s.compact().unwrap().compacted);
        let child = conversation::load_record(root, &child_id).unwrap();
        assert_eq!(child.parent_id.as_deref(), Some(parent_id.as_str()));
        assert_eq!(child.branched_at_turn, Some(1));

        s.resume(&parent_id).unwrap();
        s.compact().unwrap();
        std::fs::write(conversation::archive_path(root, &parent_id), b"{corrupt").unwrap();
        let err = s
            .rewind_to(1, RewindMode::ConversationAndFiles)
            .unwrap_err();
        assert!(err.to_string().contains("archive"), "{err}");
        assert_eq!(read(root, "note.txt"), "v1\n");
    }
}

#[cfg(unix)]
#[test]
fn rewind_persistence_failure_leaves_files_and_manifests_intact() {
    use std::os::unix::fs::PermissionsExt;

    struct RestorePerms(std::path::PathBuf, u32);
    impl Drop for RestorePerms {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(self.1));
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("note.txt"), "v0\n").unwrap();
    let mut s = build_session(
        root,
        &["note.txt"],
        vec![calls(vec![edit("e1", "note.txt", "v0", "v1")]), reply("ok")],
    );
    s.prompt("edit").unwrap();
    let conv_id = s.conversations()[0].id.clone();
    s.compact().unwrap();
    let before = conversation::load_record(root, &conv_id).unwrap();

    // Read-only dir: archive preflight passes, but the rewound archive write fails.
    let archive_dir = conversation::archive_path(root, &conv_id)
        .parent()
        .unwrap()
        .to_path_buf();
    let mode = std::fs::metadata(&archive_dir)
        .unwrap()
        .permissions()
        .mode();
    let guard = RestorePerms(archive_dir.clone(), mode);
    std::fs::set_permissions(&archive_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let err = s
        .rewind_to(1, RewindMode::ConversationAndFiles)
        .unwrap_err();
    assert!(
        err.to_string().contains("failed to save rewound archive"),
        "{err}"
    );
    assert_eq!(read(root, "note.txt"), "v1\n");
    let after = conversation::load_record(root, &conv_id).unwrap();
    assert_eq!(after.messages, before.messages);
    assert_eq!(s.rewind_points().len(), 1);

    drop(guard);
    let rw = s.rewind_to(1, RewindMode::ConversationAndFiles).unwrap();
    assert_eq!(rw.rolled_back_files, 1);
    assert_eq!(read(root, "note.txt"), "v0\n");
}

#[cfg(unix)]
#[test]
fn saved_chat_and_archive_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let messages = [Message::user("private")];
    conversation::save(root.path(), "chat", "title", &messages).unwrap();
    let archive =
        conversation::save_archive_with_turns(root.path(), "chat", &messages, &[], &[]).unwrap();
    for path in [conversation::path(root.path(), "chat").unwrap(), archive] {
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
}

#[cfg(unix)]
#[test]
fn reading_legacy_chats_repairs_permissions_without_following_links() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let messages = [Message::user("private")];
    conversation::save(root.path(), "chat", "title", &messages).unwrap();
    let chat = conversation::path(root.path(), "chat").unwrap();
    let archive =
        conversation::save_archive_with_turns(root.path(), "chat", &messages, &[], &[]).unwrap();
    for path in [&chat, &archive] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    conversation::load_record(root.path(), "chat").unwrap();
    conversation::load_archive_with_turns(root.path(), "chat").unwrap();
    for path in [&chat, &archive] {
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    let target = root.path().join("outside");
    std::fs::rename(&chat, &target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&target, &chat).unwrap();
    assert!(conversation::load_record(root.path(), "chat").is_err());
    std::fs::remove_file(&chat).unwrap();
    std::fs::hard_link(&target, &chat).unwrap();
    assert!(conversation::load_record(root.path(), "chat").is_err());
    assert_eq!(
        target.metadata().unwrap().permissions().mode() & 0o777,
        0o644
    );
}
