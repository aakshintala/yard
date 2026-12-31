//! Settings views and their text presentation.
//! Edit when operating settings are displayed to a caller.

use super::*;

/// `yard settings`: each operating key with the value in force, the file's,
/// and who set it, when and why, or why it is ignored.
pub(crate) fn view(file: &Config, store: &Store) -> Result<Vec<Value>, StoreError> {
    let rows = store.settings()?;
    let config = in_force(file, store)?;
    let mut keys = Key::all(file);
    for row in &rows {
        if !keys.iter().any(|key| key.name == row.key)
            && let Ok(key) = Key::of(file, &row.key)
        {
            keys.push(key);
        }
    }
    // A stored value whose key the file no longer has: listed with why it
    // is not used.
    let gone = rows.iter().filter(|row| {
        !keys.iter().any(|key| key.name == row.key) && Key::of(file, &row.key).is_err()
    });
    let gone: Vec<Value> = gone
        .map(|row| {
            json!({
                "key": row.key,
                "value": "",
                "file": "",
                "set": {
                    "value": row.value,
                    "by": row.by,
                    "at": row.at.0,
                    "why": row.why,
                    "ignored": row.ignored.clone().unwrap_or_else(|| {
                        "the file no longer has this key".to_string()
                    }),
                },
            })
        })
        .collect();
    let mut listed: Vec<Value> = keys
        .iter()
        .map(|key| {
            let row = rows.iter().find(|row| row.key == key.name);
            json!({
                "key": key.name,
                "value": shown(&config, key),
                "file": shown(file, key),
                "set": row.map(|row| json!({
                    "value": row.value,
                    "by": row.by,
                    "at": row.at.0,
                    "why": row.why,
                    "ignored": row.ignored,
                })),
            })
        })
        .collect();
    listed.extend(gone);
    let events = store.setting_events()?;
    for row in &mut listed {
        if row["set"].is_object() {
            let decision = events
                .iter()
                .rev()
                .find(|event| event.name == "setting.changed" && event.payload["key"] == row["key"])
                .map(|event| event.payload["decision"].clone())
                .unwrap_or(Value::Null);
            row["set"]["decision"] = decision;
        }
    }
    Ok(listed)
}

/// The operating settings as `GET /api/settings` gives them
/// (console-api.md, Amendment 13): `{key, value, default, bound, set_by,
/// why, at, ignored}` for each key `yard settings` lists. `value` is the
/// value in force and `default` the file's, each as JSON (a number, a
/// name, a list), or the text `yard settings` shows when it is not one
/// TOML value; `set_by`, `why` and `at` are null for the file's value;
/// `ignored` says why a stored value is not in force.
pub(crate) fn operating(file: &Config, store: &Store) -> Result<Vec<Value>, StoreError> {
    let as_json = |text: &str| match parse_value(text) {
        Ok(value) => serde_json::to_value(value).unwrap_or_else(|_| json!(text)),
        Err(_) => json!(text),
    };
    let mut rows = view(file, store)?;
    let config = in_force(file, store)?;
    // No [console] table: the file settings are not set, but the console
    // still shows them with their built-in defaults (D-583-1).
    if file.console.is_none() {
        for key in CONSOLE.iter().filter_map(|(name, _)| console_key(name)) {
            let value = shown(file, &key);
            match rows.iter_mut().find(|row| row["key"] == key.name) {
                // A value stored while the table was there keeps its
                // "ignored" note.
                Some(row) => {
                    row["value"] = json!(value);
                    row["file"] = json!(value);
                }
                None => rows.push(json!({"key": key.name, "value": value, "file": value})),
            }
        }
    }
    Ok(rows
        .iter()
        .map(|row| {
            let key = row["key"].as_str().unwrap_or_default();
            let set = &row["set"];
            json!({
                "key": key,
                "value": as_json(row["value"].as_str().unwrap_or_default()),
                "default": as_json(row["file"].as_str().unwrap_or_default()),
                "bound": Key::of(file, key)
                    .ok()
                    .or_else(|| console_key(key))
                    .map(|key| key.bound()),
                "input": Key::of(file, key)
                    .ok()
                    .or_else(|| console_key(key))
                    .map(|key| key.input(file, &config)),
                "set_by": set["by"],
                "decision": set["decision"],
                "why": set["why"],
                "at": set["at"],
                "ignored": set["ignored"],
            })
        })
        .collect())
}

/// A value the console sends as JSON (a whole number, true or false, a
/// name, or a list of them), as the TOML text `yard set` takes; `None` for anything else.
pub(crate) fn toml_text(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => n.as_i64().map(|n| n.to_string()),
        Value::Bool(on) => Some(on.to_string()),
        Value::String(text) => serde_json::to_string(text).ok(),
        Value::Array(list) => {
            let items: Option<Vec<String>> = list.iter().map(toml_text).collect();
            Some(format!("[{}]", items?.join(", ")))
        }
        _ => None,
    }
}

/// A subject template as TOML text.
fn template(subject: &crate::subjects::Subject) -> String {
    written(&toml::Value::String(subject.to_string())).unwrap_or_default()
}

/// Format one skill selection as a TOML table.
fn skill_selection(
    skills: std::collections::BTreeMap<String, crate::values::pipeline::SkillUse>,
) -> String {
    let values = skills
        .into_iter()
        .map(|(name, usage)| {
            let usage = match usage {
                crate::values::pipeline::SkillUse::Always => "always",
                crate::values::pipeline::SkillUse::Useful => "useful",
            };
            (name, toml::Value::String(usage.into()))
        })
        .collect();
    written(&toml::Value::Table(values)).unwrap_or_default()
}

/// `key`'s value in `config`, as TOML text: a model list by its names.
pub(super) fn shown(config: &Config, key: &Key) -> String {
    let names = |list: &[Model]| {
        let list = list
            .iter()
            .map(|entry| entry.model.clone().into())
            .collect();
        written(&toml::Value::Array(list)).unwrap_or_default()
    };
    let step = |step: &Step| match key.tier {
        Some(tier) => names(step.get(tier)),
        None if Tier::ALL
            .iter()
            .all(|tier| names(step.get(*tier)) == names(step.get(Tier::Small))) =>
        {
            names(step.get(Tier::Small))
        }
        None => Tier::ALL
            .iter()
            .map(|tier| format!("{tier} = {}", names(step.get(*tier))))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let path: Vec<&str> = key.path.iter().map(String::as_str).collect();
    match path[..] {
        ["models", name] => step_of(config, name).map(step).unwrap_or_default(),
        ["roles", role, "model"] => config
            .role(role)
            .model
            .as_ref()
            .map_or_else(|| "none".to_string(), step),
        ["pipeline", pipeline, node, "skills"] => {
            let skills = config
                .pipelines
                .get(pipeline)
                .and_then(|pipeline| pipeline.nodes.iter().find(|entry| entry.name == node))
                .and_then(|entry| entry.skills.clone())
                .unwrap_or_default();
            skill_selection(skills)
        }
        ["roles", role, "skills"] => skill_selection(config.role(role).skills.unwrap_or_default()),
        ["repos", repo, field] => config
            .repos
            .get(repo)
            .map(|repo| match field {
                "pull_requests.labels" => written(&toml::Value::Array(
                    repo.pull_requests
                        .labels
                        .iter()
                        .cloned()
                        .map(Into::into)
                        .collect(),
                ))
                .unwrap_or_default(),
                "pull_requests.draft" => repo.pull_requests.draft.to_string(),
                "pull_requests.draft_checks" => written(&toml::Value::Array(
                    repo.pull_requests
                        .draft_checks
                        .iter()
                        .cloned()
                        .map(Into::into)
                        .collect(),
                ))
                .unwrap_or_default(),
                "deep_paths" => written(&toml::Value::Array(
                    repo.deep_paths.iter().cloned().map(Into::into).collect(),
                ))
                .unwrap_or_default(),
                "open_pr_limit" => repo
                    .open_pr_limit
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
                "split_lines" => repo.split_lines.to_string(),
                "merge_method" => written(&toml::Value::String(
                    match repo.merge_method {
                        crate::ports::github::MergeMethod::Squash => "squash",
                        crate::ports::github::MergeMethod::Merge => "merge",
                    }
                    .into(),
                ))
                .unwrap_or_default(),
                "close_issue" => serde_json::to_string(&repo.close_issue).unwrap_or_default(),
                "file_flake_tickets" => repo.file_flake_tickets.to_string(),
                "merge_skip_repeat" => repo.merge_skip_repeat.to_string(),
                "alert_workflows" => repo::workflows(repo),
                "fix_cancel_after_secs" => repo.fix_cancel_after_secs.to_string(),
                "share_percent" => repo.share_percent.to_string(),
                "share_milestones" => {
                    let names = repo.share_milestones.iter().cloned().map(Into::into);
                    written(&toml::Value::Array(names.collect())).unwrap_or_default()
                }
                "ci_start_minutes" => repo.ci_start_minutes.to_string(),
                "overlap_wait_minutes" => repo.overlap_wait_minutes.to_string(),
                "failure_group_hours" => repo.failure_group_hours.to_string(),
                "pr_title" => template(&repo.pr_title.clone().unwrap_or_default()),
                "commit_message" => repo
                    .commit_message
                    .as_ref()
                    .map_or_else(|| "unset".to_string(), template),
                _ => String::new(),
            })
            .unwrap_or_default(),
        ["jobs", "job_timeout_secs"] => config.jobs.job_timeout_secs.to_string(),
        ["jobs", "check_timeout_secs"] => config.jobs.check_timeout_secs.to_string(),
        ["waits", "alert_after_minutes"] => config.waits.alert_after_minutes.to_string(),
        ["waits", "ci_minutes"] => config.waits.ci_minutes.to_string(),
        ["parks", "absent_minutes"] => config.parks.absent_minutes.to_string(),
        ["service", "host_alert_secs"] => config.service.host_alert_secs.to_string(),
        ["service", "lane_wait_move_secs"] => config.service.lane_wait_move_secs.to_string(),
        ["service", "pages"] => config.service.pages.to_string(),
        ["merge_lock_lease_secs"] => config.merge_lock_lease_secs.to_string(),
        ["alerts", "owner_after_minutes"] => config.alerts.owner_after_minutes.to_string(),
        ["alerts", "present_minutes"] => config.alerts.present_minutes.to_string(),
        // Unset, `host`'s.
        ["alerts", "yardd"] => written(
            &config
                .alerts
                .yardd
                .as_ref()
                .unwrap_or(&config.alerts.host)
                .value(),
        )
        .unwrap_or_default(),
        ["alerts", role] => config
            .alerts
            .roles()
            .iter()
            .find(|(name, _)| *name == role)
            .and_then(|(_, list)| written(&list.value()))
            .unwrap_or_default(),
        ["store", "wait_days"] => config.store.wait_days.to_string(),
        ["store", "github_call_days"] => config.store.github_call_days.to_string(),
        ["limits", name] => config
            .limits
            .get(name)
            .map(|n| n.to_string())
            .unwrap_or_default(),
        ["console", "stuck_minutes"] => config.stuck_minutes().to_string(),
        ["console", "silent_minutes"] => config.silent_minutes().to_string(),
        // Absent, the role `[tickets] unknown_filer` names hears the reply.
        ["console", "yardd_replies_to"] => written(&toml::Value::String(
            config
                .console
                .as_ref()
                .and_then(|console| console.yardd_replies_to.clone())
                .unwrap_or_else(|| config.tickets.unknown_filer.clone()),
        ))
        .unwrap_or_default(),
        ["console", "workflow_diff_max_lines"] => config
            .console
            .as_ref()
            .map_or(crate::config::DEFAULT_WORKFLOW_DIFF_MAX_LINES, |console| {
                console.workflow_diff_max_lines
            })
            .to_string(),
        ["started_limit"] => config
            .started_limit
            .map(|n| n.to_string())
            .unwrap_or_default(),
        ["dispatch_stop_after"] => config.dispatch_stop_after.to_string(),
        // With no [console] table, the defaults the upload check uses.
        ["console", name] => {
            let limits = config.file_limits();
            let kinds: Vec<crate::store::FileKind> = match &config.console {
                Some(console) => console.file_kinds.clone(),
                None => limits.kinds.into_iter().collect(),
            };
            match name {
                "file_max_bytes" => limits.max_bytes.to_string(),
                "files_max_total_bytes" => limits.max_total.to_string(),
                "file_kinds" => {
                    let words = kinds.iter().map(|kind| kind.word().into()).collect();
                    written(&toml::Value::Array(words)).unwrap_or_default()
                }
                _ => String::new(),
            }
        }
        _ => String::new(),
    }
}

/// `yard settings` as text: one line a key, `<key> = <value>`, then the
/// file's when a set value is in force, who set it, when and why, or why
/// it is ignored.
pub(crate) fn text(rows: &[Value], now: crate::types::Timestamp) -> String {
    let mut lines = Vec::new();
    for row in rows {
        let key = row["key"].as_str().unwrap_or_default();
        let value = row["value"].as_str().unwrap_or_default();
        let mut line = format!("{key} = {value}");
        if let Some(set) = row["set"].as_object() {
            let at = crate::types::Timestamp(set["at"].as_i64().unwrap_or_default());
            let who = format!(
                "set by {} at {}: {}",
                set["by"].as_str().unwrap_or_default(),
                crate::store::cards::when_words(at, now),
                set["why"].as_str().unwrap_or_default()
            );
            if let Some(decision) = set["decision"].as_i64() {
                line.push_str(&format!("; decision P-{decision}"));
            }
            match set["ignored"].as_str() {
                Some(why) => line.push_str(&format!(
                    "\tignored: {} ({who}); {why}",
                    set["value"].as_str().unwrap_or_default()
                )),
                None => line.push_str(&format!(
                    "\t(file: {}; {who})",
                    row["file"].as_str().unwrap_or_default()
                )),
            }
        }
        lines.push(line);
    }
    lines.join("\n")
}
