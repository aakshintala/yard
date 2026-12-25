//! Hand-made Codex wire examples, based on the upstream driver's tests at
//! switchyard commit 06aa6f2. None of these examples is a recording.
use harness::{Event, Usage, codex::Parser, pricing};

fn parse(lines: &str, clean: bool, stderr: &str, model: &str) -> harness::Outcome {
    let mut parser = Parser::new();
    for line in lines.lines() {
        parser.line(line);
    }
    parser.finish(clean, stderr.to_string(), Some("resume-id"), model)
}

const SUCCESS: &str = concat!(
    "{\"type\":\"thread.started\",\"thread_id\":\"thread\"}\n",
    "{\"type\":\"turn.started\"}\n",
    "{\"type\":\"item.completed\",\"item\":{\"id\":\"item_0\",\"type\":\"agent_message\",\"text\":\"hello\"}}\n",
    "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":100,\"cached_input_tokens\":40,\"output_tokens\":7}}\n",
);

#[test]
fn result_and_priced_usage() {
    let mut p = Parser::new();
    let events: Vec<_> = SUCCESS.lines().flat_map(|line| p.line(line)).collect();
    let out = p.finish(true, String::new(), None, "gpt-6.1-terra");
    let u = Usage {
        input: 60,
        output: 7,
        cache_read: 40,
        cache_write: 0,
    };
    assert_eq!(out.is_error, Some(false));
    assert_eq!(out.text, "hello");
    assert_eq!(out.session_id.as_deref(), Some("thread"));
    assert_eq!(out.usage, u);
    assert_eq!(out.last_turn, u);
    assert_eq!(out.cost_usd, pricing::cost("gpt-6.1-terra", &u));
    assert!(out.cost_estimated);
    assert!(events.contains(&Event::Usage(u)));
    assert!(events.contains(&Event::Said("hello".into())));
}

#[test]
fn unknown_model_cost_is_unknown() {
    let out = parse(SUCCESS, true, "", "not-a-model");
    assert_eq!(out.is_error, Some(false));
    assert_eq!(out.cost_usd, None);
    assert!(!out.cost_estimated);
}

#[test]
fn limit_and_provider_failures_override_partial_success() {
    for (error, limit, code) in [
        ("usage limit reached", true, None),
        ("HTTP 429 too many requests", true, Some(429)),
        ("HTTP 503 unavailable", false, Some(503)),
    ] {
        let line = serde_json::json!({"type":"turn.failed", "error":{"message":error}}).to_string();
        let out = parse(&format!("{SUCCESS}{line}\n"), true, "", "gpt-6.1-terra");
        assert_eq!(out.is_error, Some(true));
        assert_eq!(out.error.as_deref(), Some(error));
        assert_eq!(out.limit, limit);
        assert_eq!(out.api_error_status, code);
        assert!(out.text.is_empty());
    }
}

#[test]
fn missing_unreadable_and_unclean_never_succeed() {
    for stream in [
        "",
        "not json",
        "{\"type\":\"turn.completed\"}",
        "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"answer\"}}",
        "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\"}}\n{\"type\":\"turn.completed\"}",
    ] {
        let out = parse(stream, true, "", "unknown");
        assert_eq!(out.is_error, Some(true), "{stream}");
        assert_eq!(out.session_id.as_deref(), Some("resume-id"));
    }
    let out = parse(SUCCESS, false, "provider failed", "unknown");
    assert_eq!(out.error.as_deref(), Some("provider failed"));
    assert_eq!(out.is_error, Some(true));
    let out = parse(&format!("{SUCCESS}{{broken"), true, "", "unknown");
    assert_eq!(out.error.as_deref(), Some("unreadable Codex stream"));
}

#[test]
fn invalid_usage_is_unreadable() {
    for usage in [
        r#"{"input_tokens":1,"cached_input_tokens":2,"output_tokens":3}"#,
        r#"{"input_tokens":-1,"cached_input_tokens":0,"output_tokens":3}"#,
        r#"{"input_tokens":1,"output_tokens":3}"#,
    ] {
        let stream = format!(
            "{{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":\"x\"}}}}\n{{\"type\":\"turn.completed\",\"usage\":{usage}}}"
        );
        let out = parse(&stream, true, "", "unknown");
        assert_eq!(out.error.as_deref(), Some("unreadable Codex stream"));
    }
}
