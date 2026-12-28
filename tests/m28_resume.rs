use clap::Parser;
use devcode::agent::{Message, ModelError, Response, Role, ScriptedModel, Usage};
use devcode::config::Config;
use devcode::{Cli, Profile, Session};

fn reply(text: &str) -> Result<Response, ModelError> {
    Ok(Response {
        text: Some(text.into()),
        tool_calls: Vec::new(),
        usage: Usage::default(),
    })
}

fn session(root: &std::path::Path, replies: Vec<Result<Response, ModelError>>) -> Session {
    Session::new(
        root.to_path_buf(),
        Config::default(),
        Profile::Ask,
        Box::new(ScriptedModel::new(replies)),
        devcode::tools::registry(root.to_path_buf(), false),
    )
}

#[test]
fn resumed_model_receives_prior_turn_and_history_scope() {
    struct Inspect;
    impl devcode::agent::Model for Inspect {
        fn complete(&self, request: &devcode::agent::Request) -> Result<Response, ModelError> {
            assert_eq!(request.messages[0].content, "remember A17");
            assert_eq!(request.messages[1].content, "saved reply");
            assert_eq!(request.messages[2].content, "do you have our chat history?");
            assert!(request.system_prompt.contains("resumed"));
            assert!(request.system_prompt.contains("other chats"));
            reply("A17")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    session(dir.path(), vec![reply("saved reply")])
        .prompt("remember A17")
        .unwrap();
    let mut resumed = Session::new(
        dir.path().to_path_buf(),
        Config::default(),
        Profile::Build,
        Box::new(Inspect),
        devcode::tools::registry(dir.path().to_path_buf(), false),
    );
    resumed.resume("").unwrap();
    resumed.prompt("do you have our chat history?").unwrap();
}

#[test]
fn a_new_session_resumes_the_saved_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = session(dir.path(), vec![reply("hello")]);
    first.prompt("first question\nmore detail").unwrap();

    let list = devcode::conversation::list(dir.path());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "first question");
    assert_eq!(list[0].turns, 1);

    let mut second = session(dir.path(), vec![reply("again")]);
    let messages = second.resume("").unwrap();
    assert!(messages
        .iter()
        .any(|m| m.role == Role::User && m.content.contains("first question")));
    let run = second.prompt("follow up").unwrap();
    let users: Vec<&Message> = run
        .messages
        .iter()
        .filter(|m| m.role == Role::User)
        .collect();
    assert!(
        users[0].content.contains("first question"),
        "history carried over"
    );
    assert!(users.last().unwrap().content.contains("follow up"));

    let list = devcode::conversation::list(dir.path());
    assert_eq!((list.len(), list[0].turns), (1, 2));
    second.clear_history();
    let mut third = second;
    let _ = third.prompt("unrelated");
    assert_eq!(devcode::conversation::list(dir.path()).len(), 2);
}

#[test]
fn resume_of_an_unknown_id_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(dir.path(), Vec::new());
    assert!(s.resume("").is_err(), "nothing saved yet");
    assert!(s.resume("../../etc").is_err());
}

#[test]
fn manual_compact_preserves_full_history_archive() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(
        dir.path(),
        vec![
            reply("first reply"),
            reply("second reply"),
            reply("third reply"),
        ],
    );
    s.prompt("Constraint: never modify Cargo.toml").unwrap();
    s.prompt("second question").unwrap();
    s.prompt("third question").unwrap();
    assert_eq!(s.full_history().len(), 6);

    let report = s.compact().unwrap();
    assert!(report.compacted);
    assert_eq!(report.before_messages, 6);
    assert!(report.after_messages < report.before_messages);
    let archive = report.archive_path.expect("archive path returned");
    assert!(archive.exists());
    assert_eq!(s.full_history().len(), 6);
    let list = devcode::conversation::list(dir.path());
    assert_eq!(list.len(), 1, "archive must not appear as extra session");

    let mut resumed = session(dir.path(), Vec::new());
    resumed.resume(&list[0].id).unwrap();
    assert_eq!(resumed.full_history().len(), 6);
    assert!(resumed
        .full_history()
        .iter()
        .any(|m| m.content == "first reply"));
}

#[test]
fn cli_continue_and_resume_flags() {
    let c = Cli::try_parse_from(["devcode", "-c"]).unwrap();
    assert!(c.continue_last);
    let r = Cli::try_parse_from(["devcode", "--resume"]).unwrap();
    assert_eq!(r.resume.as_deref(), Some(""));
    let r = Cli::try_parse_from(["devcode", "--resume", "abc"]).unwrap();
    assert_eq!(r.resume.as_deref(), Some("abc"));
}

#[test]
fn continue_warns_about_a_newer_unreadable_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let settings = tempfile::tempdir().unwrap();
    let folder = devcode::state::dir(dir.path()).join("conversations");
    let broken = folder.join("broken.json");
    let run = || {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_devcode"))
            .current_dir(dir.path())
            .env("DEVCODE_CONFIG_DIR", settings.path())
            .env("DEVCODE_CREDENTIALS_STORE", "file")
            .args(["--plain", "--continue"])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    let age = |secs| {
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(secs);
        let file = std::fs::File::options().write(true).open(&broken).unwrap();
        file.set_modified(when).unwrap();
    };
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&broken, "{").unwrap();
    let stderr = run();
    assert!(stderr.contains("no saved conversation"), "{stderr}");
    assert!(stderr.contains("broken.json"), "{stderr}");

    let messages = [Message::user("hello")];
    devcode::conversation::save(dir.path(), "good", "hello", &messages).unwrap();
    age(3600);
    assert!(
        !run().contains("broken.json"),
        "an older file changes nothing"
    );
    std::fs::write(&broken, "{").unwrap();
    assert!(run().contains("broken.json"));
}
