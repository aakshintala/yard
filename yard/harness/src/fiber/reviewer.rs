//! What Fiber's permission reviewer did, as log events: `permission` from a
//! call's first `permission_resolved` and `reviewer_usage` from each
//! `usage_recorded` the reviewer made (Fiber's `docs/events.md`). The
//! latter breaks down usage the `usage` events already count, so the two are
//! never added together.

use serde_json::Value;

use super::{cache_write_tokens, finite, non_empty};
use crate::Event;

/// The decision of `payload` on the call `action`.
pub(super) fn permission(payload: Option<&Value>, action: Option<String>) -> Event {
    let reviewer = payload.and_then(|p| p.get("reviewer"));
    Event::Permission {
        action,
        decision: non_empty(payload, "decision").unwrap_or_default(),
        decided_by: non_empty(payload, "decided_by").unwrap_or_default(),
        reason: non_empty(payload, "reason").unwrap_or_default(),
        reviewer_model: non_empty(reviewer, "model"),
        stage: reviewer
            .and_then(|r| r.get("stage"))
            .and_then(Value::as_u64),
    }
}

/// The call `generation` when the reviewer made it, else `None`.
pub(super) fn usage(payload: Option<&Value>, generation: &str) -> Option<Event> {
    let reviewer = payload?.get("reviewer").filter(|r| r.is_object());
    reviewer?;
    let tokens = payload.and_then(|p| p.get("tokens"));
    let count = |key: &str| finite(tokens.and_then(|t| t.get(key))) as u64;
    Some(Event::ReviewerUsage {
        generation: generation.to_string(),
        purpose: non_empty(reviewer, "purpose").unwrap_or_default(),
        action: non_empty(reviewer, "action_id"),
        model: non_empty(payload, "model").unwrap_or_default(),
        input: count("input"),
        output: count("output"),
        cache_read: count("cache_read"),
        cache_write: cache_write_tokens(tokens) as u64,
        cost: payload
            .and_then(|p| p.get("cost"))
            .and_then(Value::as_f64)
            .filter(|c| c.is_finite()),
        subscription: payload
            .and_then(|p| p.get("subscription"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{FiberState, handle_line};
    use crate::{Event, Usage};
    use serde_json::{Value, json};

    fn events(lines: &[Value]) -> (FiberState, Vec<Event>) {
        let mut state = FiberState::default();
        for line in lines {
            handle_line(line.to_string().as_bytes(), &mut state);
        }
        let log = std::mem::take(&mut state.log);
        (state, log)
    }

    fn usage_line(generation: &str, reviewer: Option<Value>, cost: Value) -> Value {
        let mut line = json!({"kind":"usage_recorded","payload":{
            "generation_id":generation,"model":"p/judge","cost":cost,
            "tokens":{"input":10,"output":2,"cache_read":3,"cache_write":{"5m":4}}}});
        if let Some(reviewer) = reviewer {
            line["payload"]["reviewer"] = reviewer;
        }
        line
    }

    fn requested(action: &str) -> Value {
        json!({"kind":"tool_call_requested","action_id":action,
            "payload":{"name":"shell","arguments":{"command":"ls"}}})
    }

    fn completed(action: &str) -> Value {
        json!({"kind":"tool_call_completed","action_id":action,
            "payload":{"status":"completed"}})
    }

    /// One allow at stage 1, one block at stage 2 and one call decided with
    /// no reviewer.
    fn stream() -> Vec<Value> {
        let stage = |purpose: &str, action: &str| json!({"purpose":purpose,"action_id":action});
        let resolved = |action: &str, payload: Value| json!({"kind":"permission_resolved","action_id":action,"payload":payload});
        vec![
            requested("a1"),
            usage_line("g1", Some(stage("stage_1", "a1")), json!(0.5)),
            resolved(
                "a1",
                json!({"decision":"allow","decided_by":"reviewer",
                    "reviewer":{"model":"p/judge","stage":1}}),
            ),
            completed("a1"),
            requested("a2"),
            usage_line("g2", Some(stage("stage_2", "a2")), Value::Null),
            resolved(
                "a2",
                json!({"decision":"deny","decided_by":"reviewer","reason":"deletes data",
                    "reviewer":{"model":"p/judge","stage":2}}),
            ),
            completed("a2"),
            requested("a3"),
            resolved(
                "a3",
                json!({"decision":"allow","decided_by":"standing_rule"}),
            ),
            resolved("a3", json!({"decision":"deny","decided_by":"cancel"})),
            completed("a3"),
        ]
    }

    fn permission(
        action: &str,
        decision: &str,
        decided_by: &str,
        reason: &str,
        stage: Option<u64>,
    ) -> Event {
        Event::Permission {
            action: Some(action.into()),
            decision: decision.into(),
            decided_by: decided_by.into(),
            reason: reason.into(),
            reviewer_model: stage.map(|_| "p/judge".into()),
            stage,
        }
    }

    fn reviewer_usage(generation: &str, purpose: &str, action: &str, cost: Option<f64>) -> Event {
        Event::ReviewerUsage {
            generation: generation.into(),
            purpose: purpose.into(),
            action: Some(action.into()),
            model: "p/judge".into(),
            input: 10,
            output: 2,
            cache_read: 3,
            cache_write: 4,
            cost,
            subscription: false,
        }
    }

    #[test]
    fn each_decision_and_reviewer_call_is_logged_once() {
        let (_, log) = events(&stream());
        let kept: Vec<Event> = log
            .iter()
            .filter(|e| matches!(e, Event::Permission { .. } | Event::ReviewerUsage { .. }))
            .cloned()
            .collect();
        assert_eq!(
            kept,
            vec![
                reviewer_usage("g1", "stage_1", "a1", Some(0.5)),
                permission("a1", "allow", "reviewer", "", Some(1)),
                reviewer_usage("g2", "stage_2", "a2", None),
                permission("a2", "deny", "reviewer", "deletes data", Some(2)),
                permission("a3", "allow", "standing_rule", "", None),
            ]
        );
        let tools: Vec<_> = log
            .iter()
            .filter_map(|e| match e {
                Event::Tool { action, .. } => action.as_deref(),
                _ => None,
            })
            .collect();
        assert_eq!(tools, ["a1", "a2", "a3"]);
    }

    #[test]
    fn a_late_cost_is_logged_again_and_totals_are_unchanged() {
        let stage = json!({"purpose":"stage_1","action_id":"a1"});
        let lines = [
            requested("a1"),
            usage_line("g1", Some(stage.clone()), Value::Null),
            usage_line("g1", Some(stage.clone()), Value::Null),
            usage_line("g1", Some(stage.clone()), json!(0.5)),
            usage_line("g1", Some(stage), json!(0.5)),
        ];
        let (state, log) = events(&lines);
        assert_eq!(
            log,
            vec![
                reviewer_usage("g1", "stage_1", "a1", None),
                reviewer_usage("g1", "stage_1", "a1", Some(0.5)),
            ]
        );
        // The run's usage counts the reviewer's call once, as before.
        assert_eq!(
            state.observed_usage().map(Usage::from),
            Some(Usage {
                input: 10,
                output: 2,
                cache_read: 3,
                cache_write: 4,
            })
        );
    }
}
