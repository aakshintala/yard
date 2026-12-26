//! Hand-made Codex wire examples, based on the upstream driver's tests at
//! switchyard commit 06aa6f2, except the explicitly identified recording.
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
    assert!(events.contains(&Event::Session("thread".into())));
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
        ("unexpected status 429 too many requests", true, Some(429)),
        (
            "exceeded retry limit, last status: 503 unavailable",
            false,
            Some(503),
        ),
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

/// Published real `codex exec --json` output, CLI 0.154.0:
/// https://github.com/openai/codex/issues/46103 . Only the thread id was
/// redacted; the command, successful result and token counts are reported there.
#[test]
fn recorded_success() {
    let stream = include_str!("streams/codex-success.stdout");
    let mut parser = Parser::new();
    let events: Vec<_> = stream.lines().flat_map(|line| parser.line(line)).collect();
    let out = parser.finish(true, String::new(), None, "gpt-6.1-terra");
    assert_eq!(out.is_error, Some(false));
    assert_eq!(out.text, "OK");
    assert!(events.contains(&Event::Session("redacted-thread".into())));
    assert_eq!(
        out.usage,
        Usage {
            input: 1121,
            cache_read: 12032,
            cache_write: 0,
            output: 5
        }
    );
}

#[test]
fn status_patterns_and_stream_error() {
    for (message, expected) in [
        ("unexpected status 500 Internal Server Error: x", Some(500)),
        ("unexpected status 401 Unauthorized", Some(401)),
        ("unexpected status 429 Too Many Requests", Some(429)),
        ("unexpected status 600 x", Some(600)),
        (
            "status 200 OK; last status: 503 Service Unavailable",
            Some(503),
        ),
        ("status unknown; unexpected status 503", Some(503)),
        (
            "unexpected status 50: bad; unexpected status 503 good",
            Some(503),
        ),
        ("https://example.com/a 503 ok", None),
        ("failed fetching https://example.com/issues/500", None),
        ("upstream returned {\"status\":503}", None),
        ("unexpected status500: no space", None),
        ("unexpected status 5030: four digits", None),
        ("unexpected status 50: two digits", None),
        ("unexpected status é503: unicode", None),
        ("quota exceeded after 429 requests", None),
        ("HTTP/1.1 503 Service Unavailable", None),
    ] {
        let line = serde_json::json!({"type":"error", "message":message}).to_string();
        let out = parse(&line, false, "", "unknown");
        assert_eq!(out.is_error, Some(true), "{message}");
        assert_eq!(out.error.as_deref(), Some(message));
        assert_eq!(out.api_error_status, expected, "{message}");
        assert_eq!(out.limit, expected == Some(429), "{message}");
    }
}

#[test]
fn cache_write_is_in_usage_and_cost() {
    let stream = SUCCESS.replace(
        "\"output_tokens\":7",
        "\"output_tokens\":7,\"cache_write_input_tokens\":5",
    );
    let mut parser = Parser::new();
    let events: Vec<_> = stream.lines().flat_map(|line| parser.line(line)).collect();
    let out = parser.finish(true, String::new(), None, "gpt-6.1-terra");
    assert_eq!(out.usage.cache_write, 5);
    assert_eq!(out.last_turn.cache_write, 5);
    assert!(events.contains(&Event::Usage(out.usage)));
    assert_eq!(out.cost_usd, pricing::cost("gpt-6.1-terra", &out.usage));
}

#[test]
fn malformed_completed_item_never_succeeds() {
    for item in [
        "",
        ",\"item\":null",
        ",\"item\":{}",
        ",\"item\":5",
        ",\"item\":{\"type\":42}",
    ] {
        let stream = format!("{SUCCESS}{{\"type\":\"item.completed\"{item}}}");
        let out = parse(&stream, true, "", "unknown");
        assert_eq!(
            out.error.as_deref(),
            Some("unreadable Codex stream"),
            "{item}"
        );
    }
    let out = parse(
        &format!(
            "{SUCCESS}{{\"type\":\"item.completed\",\"item\":{{\"type\":\"command_execution\"}}}}"
        ),
        true,
        "",
        "unknown",
    );
    assert_eq!(out.is_error, Some(false));
}
