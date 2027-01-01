//! Loading the reserved owner-thread model setting.

use super::*;

fn parse(table: &str) -> Result<Config, impl std::fmt::Display + std::fmt::Debug> {
    let text = testing::full("yard.db") + table;
    Config::parse(&text, Path::new(""))
}

#[test]
fn owner_threads_are_optional_and_independent_of_wake_models() {
    let config = parse("").unwrap();
    assert!(
        config.roles.as_ref().unwrap()["surveyor"]
            .owner_threads
            .is_none()
    );
    let config = parse("\n[roles.surveyor.owner_threads]\nstart = \"opus\"\n").unwrap();
    let role = &config.roles.as_ref().unwrap()["surveyor"];
    assert_eq!(role.owner_threads.as_ref().unwrap().start, "opus");
    assert!(role.wake_models.entries().is_empty());
    let config = parse(
        "\n[roles.surveyor.wake_models]\npost = { model = \"model-a\", family = \"family-a\" }\n",
    )
    .unwrap();
    assert!(
        config.roles.as_ref().unwrap()["surveyor"]
            .owner_threads
            .is_none()
    );
}

#[test]
fn owner_threads_accept_model_steps_and_check_every_tier() {
    let table = "\n[roles.surveyor.owner_threads]\nstart = \"sonnet\"\nhaiku = { model = \"claude-haiku\", family = \"anthropic\" }\nsonnet = { small = { model = \"claude-sonnet\", family = \"anthropic\" }, normal = [{ model = \"claude-sonnet\", family = \"anthropic\" }], deep = { model = \"claude-opus\", family = \"anthropic\" } }\n";
    let config = parse(table).unwrap();
    let owner = config.roles.as_ref().unwrap()["surveyor"]
        .owner_threads
        .as_ref()
        .unwrap();
    assert_eq!(owner.entries().count(), 2);
    assert_eq!(owner.start, "sonnet");
    assert!(
        parse("\n[roles.surveyor.owner_threads]\nstart = \"opus\"\nprompt_cache = \"5m\"\n")
            .is_ok()
    );
    assert!(
        parse("\n[roles.surveyor.owner_threads]\nstart = \"opus\"\nprompt_cache = \"1h\"\n")
            .is_ok()
    );
    assert!(parse(&table.replace("claude-opus", "model-a")).is_err());
    assert!(parse(&table.replace("start = \"sonnet\"", "start = \"haiku\"")).is_ok());
}

#[test]
fn opus_entry_and_model_start_load_for_fiber_but_not_claude() {
    let entry = "\n[roles.surveyor.owner_threads]\nstart = \"model\"\nopus = { model = \"claude-opus\", family = \"anthropic\" }\n";
    let base = testing::full("yard.db");
    let fiber = base.replacen(
        "[roles.surveyor]",
        "[roles.surveyor]\nmodel = { model = \"fiber/codex/test\", family = \"openai\" }",
        1,
    ) + entry;
    Config::parse(&fiber, Path::new("")).unwrap();
    let claude = base.replacen(
        "[roles.surveyor]",
        "[roles.surveyor]\nmodel = { model = \"claude-opus\", family = \"anthropic\" }",
        1,
    ) + entry;
    let error = Config::parse(&claude, Path::new(""))
        .unwrap_err()
        .to_string();
    assert!(error.contains("owner_threads.opus"), "{error}");
}

#[test]
fn owner_threads_refuse_invalid_configurations() {
    for entry in [
        "",
        "start = \"haiku\"",
        "start = \"sonnet\"\nhaiku = { model = \"claude-haiku\", family = \"anthropic\" }",
        "start = \"opus\"\nprompt_cache = \"10m\"",
        "start = \"other\"",
        "start = \"opus\"\nopus = { model = \"fiber/other\", family = \"anthropic\" }",
        "start = \"opus\"\nunknown = { model = \"claude-haiku\", family = \"anthropic\" }",
        "start = \"haiku\"\nhaiku = { model = \"model-a\", family = \"family-a\" }",
        "start = \"haiku\"\nhaiku = { model = \"claude-haiku\" }",
        "start = \"haiku\"\nhaiku = []",
        "start = \"haiku\"\nhaiku = { model = \"claude-haiku\", family = \"anthropic\", extra = true }",
    ] {
        let table = format!("\n[roles.surveyor.owner_threads]\n{entry}\n");
        assert!(parse(&table).is_err(), "accepted {entry}");
    }
    let text = testing::full("yard.db").replace(
        "models = [\"claude-\", \"model-a\", \"model-b\"]",
        "models = [\"model-a\", \"model-b\"]",
    ) + "\n[roles.surveyor.owner_threads]\nstart = \"haiku\"\nhaiku = { model = \"claude-haiku\", family = \"anthropic\" }\n";
    let error = Config::parse(&text, Path::new("")).unwrap_err().to_string();
    assert!(
        error.contains("owner_threads.haiku") && error.contains("served by no harness"),
        "{error}"
    );
}
