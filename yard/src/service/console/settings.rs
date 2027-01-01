//! Settings on the console (console-api.md, Amendment 13): the read behind
//! the Settings screen, the owner's `yard set`, and renaming and removing a
//! passkey.
//!
//! The read gives every operating setting and the kept settings the rows
//! name (D-324-1): the script hosts, the push services and where backups
//! go. Never a secret: no key or token, and no path to a key or token file.

use crate::StoreConfig;
use serde::Deserialize;
use serde_json::{Value, json};

use super::writes::Refusal;
use super::{Answer, Console, passkey};
use crate::config::Config;
use crate::store::{OWNER, Store, StoreError};

/// The longest passkey label, in bytes.
const LABEL_MAX: usize = 64;

/// `POST /api/settings`'s body: a value, or `clear`, with why.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetBody {
    key: String,
    #[serde(default)]
    value: Option<Value>,
    #[serde(default)]
    clear: bool,
    #[serde(default)]
    why: String,
}

/// One selection addressed by its settings key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillSetBody {
    target: String,
    skill: String,
    value: String,
}

/// `POST /api/passkeys/{id}`'s body: a new label, or `remove`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasskeyBody {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    remove: bool,
}

/// The kept settings the console shows: exactly the ones its rows name.
pub(super) fn kept(config: &Config) -> Vec<Value> {
    let push_hosts: Vec<String> = match &config.console {
        Some(console) => console.push_hosts.clone(),
        None => crate::config::DEFAULT_PUSH_HOSTS
            .iter()
            .map(|host| host.to_string())
            .collect(),
    };
    // The host backups are written on is the one `yardd` runs on: the
    // configured host whose work runs in `yardd` itself.
    let host = config
        .host_order()
        .into_iter()
        .find(|name| !config.remote(name))
        .cloned();
    vec![
        json!({"key": "console.file_script_hosts", "value": config.file_script_hosts()}),
        json!({"key": "console.push_hosts", "value": push_hosts}),
        json!({
            "key": "service.backup_dir",
            "value": {
                "host": host,
                "directory": config.service.backup_dir.display().to_string(),
            },
        }),
    ]
}

/// `GET /api/skills/{name}/text`: what the skill says below its front matter,
/// at the version last read; `None` when the collection has no such skill.
/// `[skills]` is a kept setting, so the file's config names the collection.
pub(super) fn skill_text(config: &Config, name: &str) -> Result<Option<Value>, String> {
    let Some(pack) = crate::skills::Pack::of(config) else {
        return Ok(None);
    };
    let index = pack.state().index.unwrap_or_default();
    let Some(skill) = index.skill(name) else {
        return Ok(None);
    };
    let text = pack.said(skill)?;
    Ok(Some(json!({"name": skill.name, "text": text})))
}

/// `GET /api/skills`: the collection and the selections in force.
pub(super) fn skills_read(file: &Config, store: &Store) -> Result<Value, StoreError> {
    use crate::values::pipeline::{NodeType, SkillUse};
    use crate::values::ticket::{ReviewKind, TicketKind};
    let config = crate::settings::in_force(file, store)?;
    let (configured, version, read_at, skills) = match crate::skills::Pack::of(&config) {
        None => (false, None, None, Vec::new()),
        Some(pack) => {
            let state = pack.state();
            let (version, skills) = match state.index {
                Some(index) => (Some(index.version), index.skills.into_iter().map(|skill| {
                    json!({"name": skill.name, "description": skill.description, "bytes": skill.size})
                }).collect()),
                None => (None, Vec::new()),
            };
            (true, version, state.read_at, skills)
        }
    };
    let selection = |skills: &Option<std::collections::BTreeMap<String, SkillUse>>| {
        skills
            .as_ref()
            .into_iter()
            .flatten()
            .map(|(name, value)| {
                (
                    name.clone(),
                    match value {
                        SkillUse::Always => "always",
                        SkillUse::Useful => "useful",
                    },
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let labels = store.role_names()?;
    let roles: Vec<_> = config.role_names().into_iter().map(|name| {
        json!({"name": name, "display_name": labels.get(name).map_or(name, String::as_str), "skills": selection(&config.role(name).skills)})
    }).collect();
    let mut names: Vec<_> = config.pipelines.pipelines.keys().cloned().collect();
    if !names.iter().any(|name| name == "default") {
        names.push("default".into());
    }
    names.sort();
    let pipelines: Vec<_> = names
        .into_iter()
        .filter_map(|name| {
            let pipeline = config.pipelines.get(&name)?;
            let repos: Vec<_> = config
                .repos
                .iter()
                .filter(|(_, repo)| {
                    [TicketKind::Task, TicketKind::Bug, TicketKind::Sweep]
                        .into_iter()
                        .any(|kind| {
                            repo.pipeline
                                .as_ref()
                                .map_or("default", |choice| choice.name(kind))
                                == name
                        })
                })
                .map(|(repo, _)| repo.clone())
                .collect();
            let nodes: Vec<_> = pipeline.nodes.iter().filter_map(|node| {
            let label = match node.kind {
                NodeType::Job(brief) => brief.name(),
                NodeType::Review(ReviewKind::Code) => "code review",
                NodeType::Review(ReviewKind::Behaviour) => "behaviour review",
                NodeType::Review(ReviewKind::Verify) => "verify",
                NodeType::Review(ReviewKind::Merge) => "merge review",
                _ => return None,
            };
            Some(json!({"name": node.name, "label": label, "skills": selection(&node.skills)}))
        }).collect();
            Some(json!({"name": name, "repos": repos, "nodes": nodes}))
        })
        .collect();
    Ok(
        json!({"configured": configured, "version": version, "read_at": read_at, "skills": skills, "roles": roles, "pipelines": pipelines}),
    )
}

/// `GET /api/settings`'s value.
pub(super) fn read(config: &Config, store: &Store) -> Result<Value, StoreError> {
    Ok(json!({
        "operating": crate::settings::operating(config, store)?,
        "kept": kept(config),
        "files": { "used_bytes": store.files_used_bytes()? },
    }))
}

/// A JSON body, or 415 or 400.
fn body_of<T: serde::de::DeserializeOwned>(
    content_type: Option<&str>,
    body: &[u8],
) -> Result<T, Refusal> {
    let json = content_type
        .and_then(|value| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"));
    if !json {
        return Err(Refusal::new(
            415,
            "send the body as Content-Type: application/json",
        ));
    }
    serde_json::from_slice(body).map_err(|error| Refusal::new(400, format!("bad body: {error}")))
}

impl Console {
    /// `POST /api/skills/set`: change one skill as the owner.
    pub(super) fn skill_set(
        &self,
        by: &passkey::Admitted,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Answer {
        let done = body_of::<SkillSetBody>(content_type, body).and_then(|set| {
            let file = self.config.get();
            let store = Store::open_configured(&file, self.clock.clone())?;
            by.run(&store, || {
                let event = crate::settings::set_one_skill(
                    &file,
                    &store,
                    &set.target,
                    &set.skill,
                    &set.value,
                    OWNER,
                )
                .map_err(|error| match error {
                    StoreError::SettingRefused(why) => Refusal::new(400, why),
                    error => Refusal::from(error),
                })?;
                Ok((
                    json!({"ok": true, "text": "From the next job", "event": event.payload}),
                    None,
                ))
            })
        });
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    /// `POST /api/settings`: `yard set` by `owner`, held as admin's is.
    pub(super) fn settings_write(
        &self,
        by: &passkey::Admitted,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Answer {
        let done = body_of::<SetBody>(content_type, body).and_then(|set| {
            let text = match (&set.value, set.clear) {
                (Some(_), true) | (None, false) => {
                    return Err(Refusal::new(
                        400,
                        "send a value, or \"clear\": true, and not both",
                    ));
                }
                (None, true) => None,
                (Some(value), false) => {
                    Some(crate::settings::toml_text(value).ok_or_else(|| {
                        Refusal::new(
                            400,
                            "a value is a whole number, true or false, a name, or a list of them",
                        )
                    })?)
                }
            };
            let file = self.config.get();
            let store = Store::open_configured(&file, self.clock.clone())?;
            by.run(&store, || {
                let event =
                    crate::settings::set(&file, &store, &set.key, text.as_deref(), OWNER, &set.why)
                        .map_err(|error| match error {
                            StoreError::SettingRefused(why) => Refusal::new(400, why),
                            error => Refusal::from(error),
                        })?;
                let words = match text {
                    Some(_) => format!(
                        "{} is {}: the next use takes it",
                        set.key,
                        event.payload["to"].as_str().unwrap_or_default()
                    ),
                    None => format!("{}: the default is back in force", set.key),
                };
                Ok((
                    json!({ "ok": true, "text": words, "event": event.payload }),
                    None,
                ))
            })
        });
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    /// `POST /api/passkeys/{id}`: rename a passkey, or remove one that is
    /// not the last.
    pub(super) fn passkey_write(
        &self,
        by: &passkey::Admitted,
        id: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Answer {
        let done = body_of::<PasskeyBody>(content_type, body).and_then(|change| {
            let id: i64 = id
                .parse()
                .map_err(|_| Refusal::new(404, "no such passkey"))?;
            let label = match (&change.label, change.remove) {
                (Some(_), true) | (None, false) => {
                    return Err(Refusal::new(
                        400,
                        "send a \"label\", or \"remove\": true, and not both",
                    ));
                }
                (Some(label), false) => {
                    let label = label.trim();
                    if label.is_empty() || label.chars().any(char::is_control) {
                        return Err(Refusal::new(400, "give the passkey a name"));
                    }
                    if label.len() > LABEL_MAX {
                        return Err(Refusal::new(
                            400,
                            format!("keep the name under {LABEL_MAX} bytes"),
                        ));
                    }
                    Some(label.to_string())
                }
                (None, true) => None,
            };
            let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
            by.run(&store, || {
                let live = store.owner_credentials()?;
                let Some(credential) = live.iter().find(|c| c.id == id) else {
                    return Err(Refusal::new(404, "no such passkey"));
                };
                let text = match &label {
                    Some(label) => {
                        store.rename_owner_credential(id, label, OWNER)?;
                        format!("Renamed {} to {label}", credential.label)
                    }
                    None if live.len() == 1 => {
                        return Err(Refusal::new(
                            409,
                            "this is your only passkey: add another before removing it",
                        ));
                    }
                    None => {
                        store.revoke_owner_credential(id, OWNER)?;
                        format!("Removed {}", credential.label)
                    }
                };
                Ok((json!({ "ok": true, "text": text }), None))
            })
        });
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }
}
