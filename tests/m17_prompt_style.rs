use devcode::Profile;

#[test]
fn profile_prompts_keep_reply_and_test_rules() {
    for profile in [Profile::Ask, Profile::Plan, Profile::Build] {
        let prompt = profile.system_prompt();
        for rule in [
            "one short line",
            "no lists of what you can do",
            "Do not explore",
        ] {
            assert!(prompt.contains(rule), "{}: missing {rule}", profile.name());
        }
    }
    for prompt in [
        Profile::Build.system_prompt(),
        Profile::Build.system_prompt_for(None),
        Profile::Build.system_prompt_for(Some("cargo test")),
    ] {
        for rule in [
            "Add or update focused tests",
            "reproduce bugs",
            "Simplify",
            "edge cases",
            "Report checks",
        ] {
            assert!(prompt.contains(rule), "missing {rule}");
        }
        assert!(!prompt.contains("Do not add tests"));
    }
}
