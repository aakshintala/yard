//! The shipped canary must name drivers the harness can actually run.

#[test]
fn shipped_canary_drivers_are_available() {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../../eval/canary/config.json")).unwrap();
    let drivers = config["drivers"].as_object().expect("drivers is an object");
    assert!(drivers.contains_key("codex"));
    assert!(drivers.contains_key("antigravity"));
    assert_eq!(
        config["drivers"]["antigravity"]["model"],
        "gemini-4-neon-medium"
    );
    assert_eq!(config["drivers"]["pi"]["program"], "pi");
    assert_eq!(config["drivers"]["pi"]["model"], "openai/gpt-6-luna");
    for name in drivers.keys() {
        assert!(
            harness::Driver::named(name).is_some(),
            "unknown driver: {name}"
        );
    }
}
