//! The hub's driver-command builders: the exact bytes yard sends Fiber's
//! hub for each command.

/// Exact driver-command bytes. `start` carries no `session_id` and no
/// content; `subscribe`, `prompt` and `close` name the session. No `cancel`
/// or `reply` builder exists: the client never sends them. `env` is
/// `start`'s list of `NAME=value` pairs the hub sets in the session's tool
/// environment (Fiber's `docs/invocation.md`, "A session's environment"),
/// sent only when not empty.
pub(super) fn start_command_with_overrides(
    id: &str,
    workspace: &str,
    model: &str,
    overrides: &[String],
    env: &[String],
) -> String {
    let mut args = serde_json::Map::new();
    args.insert("workspace".to_string(), workspace.into());
    if !model.is_empty() {
        args.insert("model".to_string(), model.into());
    }
    args.insert("supervised".to_string(), true.into());
    if !overrides.is_empty() {
        args.insert("overrides".to_string(), serde_json::json!(overrides));
    }
    if !env.is_empty() {
        args.insert("env".to_string(), serde_json::json!(env));
    }
    serde_json::json!({
        "id": id,
        "command": "start",
        "args": args,
    })
    .to_string()
}

pub(in crate::fiber) fn subscribe_command(id: &str, session_id: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "subscribe",
        "session_id": session_id,
        "args": {"level": "full"},
    })
    .to_string()
}

/// The cleanup subscribe: same shape, but at `summary`, which reads no log
/// and adds nothing to `clients`.
pub(in crate::fiber) fn subscribe_summary_command(id: &str, session_id: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "subscribe",
        "session_id": session_id,
        "args": {"level": "summary"},
    })
    .to_string()
}

pub fn prompt_command(id: &str, session_id: &str, prompt: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "prompt",
        "session_id": session_id,
        "args": {"content": [{"type": "text", "text": prompt}]},
    })
    .to_string()
}

pub fn steer_command(id: &str, session_id: &str, prompt: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "steer",
        "session_id": session_id,
        "args": {"content": [{"type": "text", "text": prompt}]},
    })
    .to_string()
}

pub fn cancel_command(id: &str, session_id: &str) -> String {
    serde_json::json!({"id":id,"command":"cancel","session_id":session_id}).to_string()
}

/// Switches a session's thinking level at its next turn boundary
/// (docs/invocation.md, `model`); the model is named again, unchanged.
pub(super) fn model_command(id: &str, session_id: &str, model: &str, thinking: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "model",
        "session_id": session_id,
        "args": {"model": model, "thinking": thinking},
    })
    .to_string()
}

pub(super) fn add_directory_command(id: &str, session_id: &str, path: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "add_directory",
        "session_id": session_id,
        "args": {"path": path},
    })
    .to_string()
}

pub(super) fn close_command(id: &str, session_id: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "close",
        "session_id": session_id,
    })
    .to_string()
}

pub(in crate::fiber) fn close_now_command(id: &str, session_id: &str) -> String {
    serde_json::json!({
        "id": id,
        "command": "close",
        "session_id": session_id,
        "args": {"now": true},
    })
    .to_string()
}
