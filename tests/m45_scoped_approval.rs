use devcode::approval::ApprovalPrompt;
use std::io::Cursor;

#[test]
fn file_approval_covers_only_the_named_file() {
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"file\nno\n"), Vec::new(), true, false);
    assert!(prompt.request_edit("src/a.rs", "old", "first").unwrap());
    assert!(prompt.request_edit("src/a.rs", "first", "second").unwrap());
    assert!(!prompt.request_edit("src/b.rs", "old", "unrelated").unwrap());
    assert!(!prompt.always_approved);
}

#[test]
fn scoped_file_approval_never_authorizes_a_destructive_command() {
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"file\nno\n"), Vec::new(), true, false);
    assert!(prompt.request_edit("src/a.rs", "old", "new").unwrap());
    assert!(!prompt
        .request_command("rm src/a.rs", "destructive")
        .unwrap());
}

#[test]
fn file_approval_does_not_match_path_prefixes() {
    let mut prompt = ApprovalPrompt::new(Cursor::new(b"file\nno\n"), Vec::new(), true, false);
    assert!(prompt.request_edit("src/a.rs", "old", "new").unwrap());
    assert!(!prompt
        .request_edit("src/a.rs.backup", "old", "new")
        .unwrap());
}
