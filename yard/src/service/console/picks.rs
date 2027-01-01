//! The owner's model and effort pick per thread: its writes, and what the
//! reads say of it and of each reply's model
//! (`docs/design/console-api.md`, "Model picks"). Which model a pick gives
//! a run is in `activations/wake_model.rs`.
//!
//! Holds: The values a pick takes, and the names models are shown by.
//!
//! Edit it for: What a pick's write refuses, or what a read shows of
//! picks and models. The table is in `store/thread_picks.rs`.

use serde::Deserialize;
use serde_json::{Value, json};

use super::writes::{Refusal, parse, post_id};
use crate::activations::next_thread_model;
use crate::config::{Config, Model, Role};
use crate::store::{Store, StoreError, Subject, SubjectKind};
use crate::types::Tier;

const MODELS: [&str; 4] = ["auto", "haiku", "sonnet", "opus"];
const EFFORTS: [&str; 4] = ["auto", "low", "medium", "high"];

/// The picks a write gives; one left out stays as it is.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct Pick {
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Pick {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none()
    }

    /// Refuse an unknown value, before anything is written.
    pub fn check(&self) -> Result<(), Refusal> {
        for (name, value, known) in [
            ("model", &self.model, MODELS),
            ("effort", &self.effort, EFFORTS),
        ] {
            if let Some(value) = value
                && !known.contains(&value.as_str())
            {
                let known = known.join(", ");
                return Err(Refusal::new(400, format!("`{name}` is one of {known}")));
            }
        }
        Ok(())
    }

    /// Store the picks given on the owner's thread that post `id` is in.
    /// The caller's transaction undoes its post when this refuses.
    pub fn set(&self, store: &Store, id: i64) -> Result<(), Refusal> {
        if self.is_empty() {
            return Ok(());
        }
        let Some(root) = store.owner_thread_root(id)? else {
            return Err(not_owners(id));
        };
        store.set_thread_pick(root, self.model.as_deref(), self.effort.as_deref())?;
        Ok(())
    }
}

fn not_owners(id: i64) -> Refusal {
    Refusal::new(400, format!("post {id} is in no thread the owner started"))
}

/// `POST /api/topics/{id}/model`.
pub(super) fn write(store: &Store, id: &str, body: &[u8]) -> Result<(Value, Option<i64>), Refusal> {
    let pick: Pick = parse(body)?;
    if pick.is_empty() {
        return Err(Refusal::new(400, "send `model`, `effort` or both"));
    }
    pick.check()?;
    let id = post_id(id)?;
    store.joined(|| -> Result<(), Refusal> {
        // The old conversation's root is no thread of its own.
        if store.moved_role(id)?.is_some() {
            return Err(not_owners(id));
        }
        pick.set(store, id)
    })?;
    Ok((json!({ "ok": true, "text": "Saved" }), None))
}

/// The name a recorded `model[:effort]` is shown by.
fn shown(recorded: &str) -> &str {
    let id = recorded.split(':').next().unwrap_or(recorded);
    if !id.starts_with("claude-") {
        return id;
    }
    ["Haiku", "Sonnet", "Opus"]
        .into_iter()
        .find(|name| id.contains(&name.to_lowercase()))
        .unwrap_or(id)
}

/// The role's `model`, when it has one.
fn normal(role: &Role) -> Option<&Model> {
    role.model.as_ref()?.get(Tier::Normal).first()
}

/// Add `models` and `efforts`, the picks each role offers, to nav's rows.
pub(super) fn nav(config: &Config, mut value: Value) -> Value {
    for row in value["direct"].as_array_mut().into_iter().flatten() {
        let role = config.role(row["role"].as_str().unwrap_or_default());
        let mut models = Vec::new();
        let mut efforts: &[&str] = &[];
        if let Some(setting) = &role.owner_threads {
            models.extend(setting.entries().map(|(name, _)| name));
            if setting.opus.is_none()
                && normal(&role).is_some_and(|model| {
                    model.model.starts_with("claude-") && model.model.contains("opus")
                })
            {
                models.push("opus");
            }
            let has_effort = setting
                .entries()
                .filter_map(|(_, step)| step.get(Tier::Normal).first())
                .chain(normal(&role))
                .any(|model| model.effort.is_some());
            if has_effort {
                efforts = &EFFORTS[1..];
            }
        }
        row["models"] = json!(models);
        row["efforts"] = json!(efforts);
    }
    value
}

/// Add the pick fields to the thread of `row["id"]`: all null unless it is
/// the owner's thread of a role with `owner_threads`.
fn pick_fields(store: &Store, config: &Config, row: &mut Value) -> Result<(), StoreError> {
    row["model_pick"] = Value::Null;
    row["effort_pick"] = Value::Null;
    row["model_now"] = Value::Null;
    let Some(root) = row["id"].as_i64() else {
        return Ok(());
    };
    if store.owner_thread_root(root)? != Some(root) {
        return Ok(());
    }
    // The Direct role; else whom the root is to, else a role in the thread.
    let names = match store.split_direct_role(root)? {
        Some(role) => vec![role],
        None => {
            let topic = store.topic(root)?;
            let mut names = vec![topic.root.addressee];
            names.extend(topic.subscribers);
            names
        }
    };
    let Some((name, role)) = names
        .into_iter()
        .map(|name| {
            let role = config.role(&name);
            (name, role)
        })
        .find(|(_, role)| role.owner_threads.is_some())
    else {
        return Ok(());
    };
    let (model, effort) = store.thread_pick(root)?;
    row["model_pick"] = json!(model);
    row["effort_pick"] = json!(effort);
    row["model_now"] = json!(model_now(store, &name, &role, root)?.as_deref().map(shown));
    Ok(())
}

/// The recorded model the next run of `name` in the thread would take, by
/// the rule that starts it.
fn model_now(
    store: &Store,
    name: &str,
    role: &Role,
    root: i64,
) -> Result<Option<String>, StoreError> {
    let Some(normal) = normal(role) else {
        return Ok(None);
    };
    let subject = Subject {
        kind: SubjectKind::Topic,
        id: Some(root),
        wake: None,
    };
    let session = store.find_session(name, subject, None, false)?;
    let session = session.map(|session| session.id);
    let model = next_thread_model(store, role, name, root, session, normal)?;
    Ok(Some(model.recorded()))
}

/// Add the pick fields and each post's `model` to `GET /api/topics/{id}`.
pub(super) fn thread(
    store: &Store,
    config: &Config,
    mut value: Value,
) -> Result<Value, StoreError> {
    pick_fields(store, config, &mut value)?;
    for post in value["posts"].as_array_mut().into_iter().flatten() {
        let model = match post["id"].as_i64() {
            Some(id) => store.post_model(id)?,
            None => None,
        };
        post["model"] = json!(model.as_deref().map(shown));
    }
    Ok(value)
}

/// Add the pick fields to each row of `GET /api/direct/{role}`.
pub(super) fn direct(
    store: &Store,
    config: &Config,
    mut value: Value,
) -> Result<Value, StoreError> {
    for row in value["topics"].as_array_mut().into_iter().flatten() {
        pick_fields(store, config, row)?;
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn nav_offers_opus_only_when_available_and_fiber_ids_are_shown_verbatim() {
        let base = crate::config::testing::full("yard.db");
        let config_for = |entry: &str| {
            let text = base.replacen(
                "[roles.surveyor]",
                "[roles.surveyor]\nmodel = { model = 'fiber/codex/opus-test', family = 'openai' }",
                1,
            ) + &format!("\n[roles.surveyor.owner_threads]\nstart = 'model'\n{entry}\n");
            Config::parse(&text, Path::new("")).unwrap()
        };
        let rows = json!({"direct": [{"role": "surveyor"}]});
        let without = config_for("");
        assert_eq!(
            nav(&without, rows.clone())["direct"][0]["models"],
            json!([])
        );
        let with = config_for("opus = { model = 'claude-opus-test', family = 'anthropic' }");
        assert_eq!(nav(&with, rows)["direct"][0]["models"], json!(["opus"]));
        assert_eq!(shown("fiber/codex/opus-test:high"), "fiber/codex/opus-test");
        assert_eq!(shown("claude-opus-test:high"), "Opus");
    }
}
