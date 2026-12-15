use devcode::Profile;

#[test]
fn every_profile_prompt_asks_for_brief_replies_and_no_unrequested_work() {
    for profile in [Profile::Ask, Profile::Plan, Profile::Build] {
        let prompt = profile.system_prompt();
        assert!(prompt.contains("one short line"), "{}", profile.name());
        assert!(
            prompt.contains("no lists of what you can do"),
            "{}",
            profile.name()
        );
        assert!(prompt.contains("Do not explore"), "{}", profile.name());
    }
}

#[test]
fn build_owns_behavior_and_regression_coverage_in_every_configuration() {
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
