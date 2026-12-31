//! Settings approval policy and its transactional application.
//! Edit for changes to which repo changes need approval or replay protection.

use super::*;

/// Set a value with its ratified post, when the change needs one. Approval,
/// replay protection and the write share one transaction.
pub(crate) fn set_decided(
    file: &Config,
    store: &Store,
    name: &str,
    text: Option<&str>,
    attribution: (&str, &str),
    decision: Option<i64>,
) -> Result<SettingEvent, StoreError> {
    set_retaining(file, store, name, text, attribution, decision, None)
}

/// Apply a one-skill edit while retaining unchanged names absent from the pack.
pub(super) fn set_retaining(
    file: &Config,
    store: &Store,
    name: &str,
    text: Option<&str>,
    attribution: (&str, &str),
    decision: Option<i64>,
    retained: Option<&toml::Table>,
) -> Result<SettingEvent, StoreError> {
    let (by, why) = attribution;
    let refused = StoreError::SettingRefused;
    let why = why.trim();
    if why.is_empty() {
        return Err(refused(
            "--why is required: say why the value changes".into(),
        ));
    }
    if why.len() > WHY_MAX {
        return Err(refused(format!(
            "--why is at most {WHY_MAX} bytes; this one is {}",
            why.len()
        )));
    }
    let (key, value) = asked(file, name, text, by, retained).map_err(refused)?;
    store.joined(|| {
        store.try_setting(name, value.as_deref(), by, file.chief(), |rows| {
            loads(file, name, rows)
        })?;
        let needed = if key.path[0] == "repos" {
            decision_needed(file, store, name, text, by)?
        } else {
            false
        };
        if !needed && decision.is_some() {
            return Err(refused(format!("{name}: this change needs no decision")));
        }
        if needed {
            let id = decision.ok_or_else(|| refused(format!("{name}: --decision is required")))?;
            let last = store
                .setting_events()?
                .into_iter()
                .rev()
                .find(|event| event.name == "setting.changed" && event.payload["key"] == name)
                .map(|event| event.at);
            store.check_setting_decision(id, by, &new_line(&key, value.as_deref()), last)?;
        }
        store.set_setting_approved(
            name,
            value.as_deref(),
            (by, why, decision),
            file.chief(),
            |rows| loads(file, name, rows),
        )
    })
}

/// Whether this validated change requires a ratified post. Admin and the
/// owner need none; roles cannot use an `enforce` setting to bypass it.
pub(crate) fn decision_needed(
    file: &Config,
    store: &Store,
    name: &str,
    text: Option<&str>,
    by: &str,
) -> Result<bool, StoreError> {
    let (key, _) = asked(file, name, text, by, None).map_err(StoreError::SettingRefused)?;
    if crate::store::holds_settings(by) || key.path[0] != "repos" {
        return Ok(false);
    }
    let current = in_force(file, store)?;
    let repo = &key.path[1];
    let field = key.path[2].as_str();
    if field == "deep_paths" {
        let target: Vec<String> = match text {
            Some(text) => parse_value(text)
                .map_err(StoreError::SettingRefused)?
                .try_into()
                .map_err(|error: toml::de::Error| StoreError::SettingRefused(error.to_string()))?,
            None => file.repos[repo].deep_paths.clone(),
        };
        return Ok(current.repos[repo]
            .deep_paths
            .iter()
            .any(|entry| !target.contains(entry)));
    }
    Ok(
        matches!(field, "pull_requests.draft" | "pull_requests.draft_checks")
            && (text.is_some() || shown(&current, &key) != shown(file, &key)),
    )
}

fn new_line(key: &Key, value: Option<&str>) -> String {
    let name = repo::toml_name(&key.path[1], &key.path[2]);
    match value {
        Some(value) => format!("{name} = {value}"),
        None => format!("clear {name}"),
    }
}
