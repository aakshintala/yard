//! The skills pack index, `GET /api/skills` (console-api.md, GET /api/skills).

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::json;

use super::picture::WriteError;
use super::{Fetch, ReadError, auth, files};
use crate::platform::Passkey;

/// Reads the latest pack index, including whether a pack is configured or has been read yet.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str) -> Result<Pack, ReadError> {
    super::read(fetch, &format!("{origin}/api/skills"))
}

#[derive(Deserialize)]
struct Text {
    text: String,
}

/// What the skill `name` says below its front matter, `GET /api/skills/{name}/text`.
pub(crate) fn text(fetch: &dyn Fetch, origin: &str, name: &str) -> Result<String, ReadError> {
    let url = format!("{origin}/api/skills/{}/text", files::encode(name));
    super::read::<Text>(fetch, &url).map(|t| t.text)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Pack {
    pub(crate) configured: bool,
    pub(crate) version: Option<String>,
    pub(crate) read_at: Option<i64>,
    pub(crate) skills: Vec<Skill>,
    #[serde(default)]
    pub(crate) roles: Vec<Role>,
    #[serde(default)]
    pub(crate) pipelines: Vec<Pipeline>,
}

/// A role and the skills selected for its activations.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Role {
    pub(crate) name: String,
    pub(crate) display_name: String,
    pub(crate) skills: BTreeMap<String, String>,
}

/// Repositories using the same pipeline share the selections of its nodes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Pipeline {
    pub(crate) name: String,
    pub(crate) repos: Vec<String>,
    pub(crate) nodes: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Node {
    pub(crate) name: String,
    pub(crate) label: String,
    pub(crate) skills: BTreeMap<String, String>,
}

/// Changes one selection with the owner's one-use signed write.
pub(crate) fn set(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    target: &str,
    skill: &str,
    value: &str,
) -> Result<String, WriteError> {
    auth::signed(
        fetch,
        passkey,
        origin,
        "/api/skills/set",
        &json!({"target": target, "skill": skill, "value": value}),
    )
    .map(|answer| answer.text)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Skill {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) bytes: u64,
}

/// A settings row and the selection shared by all repositories in its pipeline.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Target {
    pub(crate) group: Option<String>,
    pub(crate) label: String,
    pub(crate) key: String,
    pub(crate) selected: BTreeMap<String, String>,
}

/// One collection skill or a selected name no longer in the collection.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Selection {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) value: String,
    pub(crate) missing: bool,
}

impl Pack {
    /// The pack with `skill` of the target `key` at `value`, as a write that was done leaves it.
    pub(crate) fn select(&mut self, key: &str, skill: &str, value: &str) {
        let roles = self
            .roles
            .iter_mut()
            .map(|r| (format!("roles.{}.skills", r.name), &mut r.skills));
        let nodes = self.pipelines.iter_mut().flat_map(|p| {
            let pipeline = &p.name;
            p.nodes.iter_mut().map(move |n| {
                let key = format!("pipeline.{pipeline}.{}.skills", n.name);
                (key, &mut n.skills)
            })
        });
        for (_, skills) in roles.chain(nodes).filter(|(k, _)| k == key) {
            skills.insert(skill.to_owned(), value.to_owned());
        }
    }

    /// Roles precede pipeline nodes; a pipeline is shown once for all its repositories.
    pub(crate) fn targets(&self) -> Vec<Target> {
        if !self.configured {
            return Vec::new();
        }
        let mut roles: Vec<_> = self.roles.iter().collect();
        roles.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then(a.name.cmp(&b.name))
        });
        let mut result: Vec<_> = roles
            .into_iter()
            .map(|role| Target {
                group: None,
                label: role.display_name.clone(),
                key: format!("roles.{}.skills", role.name),
                selected: role.skills.clone(),
            })
            .collect();
        for pipeline in &self.pipelines {
            if pipeline.repos.is_empty() {
                continue;
            }
            let group = pipeline.repos.join(", ");
            for node in &pipeline.nodes {
                let mut chars = node.label.chars();
                let label = match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect(),
                    None => node.name.clone(),
                };
                result.push(Target {
                    group: Some(group.clone()),
                    label,
                    key: format!("pipeline.{}.{}.skills", pipeline.name, node.name),
                    selected: node.skills.clone(),
                });
            }
        }
        result
    }

    /// Counts selected names, including missing ones; unknown sizes contribute no bytes.
    pub(crate) fn summary(&self, target: &Target) -> (usize, u64) {
        let count = target
            .selected
            .values()
            .filter(|value| *value != "off")
            .count();
        let bytes: u64 = self
            .skills
            .iter()
            .filter(|skill| {
                target
                    .selected
                    .get(&skill.name)
                    .is_some_and(|value| value == "always")
            })
            .map(|skill| skill.bytes)
            .sum();
        (count, bytes.saturating_add(200) / 400 * 100)
    }

    /// Collection entries and missing selected names, filtered by name or description.
    pub(crate) fn selections(&self, target: &Target, query: &str) -> Vec<Selection> {
        let query = query.to_lowercase();
        let mut entries: Vec<_> = self
            .skills
            .iter()
            .map(|skill| Selection {
                name: skill.name.clone(),
                description: skill.description.clone(),
                value: target
                    .selected
                    .get(&skill.name)
                    .cloned()
                    .unwrap_or_else(|| "off".into()),
                missing: false,
            })
            .collect();
        entries.extend(
            target
                .selected
                .iter()
                .filter(|(name, value)| {
                    *value != "off" && !self.skills.iter().any(|skill| &skill.name == *name)
                })
                .map(|(name, value)| Selection {
                    name: name.clone(),
                    description: "Not in the collection".into(),
                    value: value.clone(),
                    missing: true,
                }),
        );
        entries.retain(|entry| {
            entry.name.to_lowercase().contains(&query)
                || entry.description.to_lowercase().contains(&query)
        });
        entries
    }

    /// Matches the picker query, putting name prefixes ahead of other name or description hits.
    /// A stable partition preserves the pack's order within each group.
    pub(crate) fn choices(&self, query: &str) -> Vec<&Skill> {
        if !self.configured {
            return Vec::new();
        }
        let query = query.to_lowercase();
        let (first, rest): (Vec<_>, Vec<_>) = self
            .skills
            .iter()
            .partition(|skill| skill.name.to_lowercase().starts_with(&query));
        first
            .into_iter()
            .chain(rest.into_iter().filter(|skill| {
                skill.name.to_lowercase().contains(&query)
                    || skill.description.to_lowercase().contains(&query)
            }))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, Passkeys};

    #[test]
    fn settings_groups_and_summarizes_selections_including_missing_skills() {
        let fake = Fake::console();
        let pack = get(&fake, "https://yard.example").unwrap();
        let targets = pack.targets();
        assert_eq!(targets.len(), 3);
        assert_eq!(
            (&targets[0].label, &targets[0].key),
            (&"Chief".into(), &"roles.chief.skills".into())
        );
        assert_eq!(
            targets[1].group.as_deref(),
            Some("example/app, example/service")
        );
        assert_eq!(targets[1].label, "Build");
        assert_eq!(targets[2].label, "Code review");
        assert_eq!(targets[2].key, "pipeline.default.review.skills");
        assert_eq!(pack.summary(&targets[0]), (2, 0));
        assert_eq!(pack.summary(&targets[2]), (1, 1100));
        let entries = pack.selections(&targets[0], "retired");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].description, "Not in the collection");
        assert_eq!(entries[0].value, "always");
        assert!(entries[0].missing);
        assert_eq!(pack.selections(&targets[1], "BUG")[0].name, "diagnose");
        let mut empty = pack.clone();
        empty.configured = false;
        assert!(empty.targets().is_empty());
    }

    #[test]
    fn selection_write_signs_the_exact_target_skill_and_value() {
        let fake = Fake::console();
        fake.require_assertion();
        let passkey = Passkeys::signing();
        set(
            &fake,
            &passkey,
            "https://yard.example",
            "roles.chief.skills",
            "diagnose",
            "always",
        )
        .unwrap();
        let written = fake.written();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].1, "https://yard.example/api/skills/set");
        let body: serde_json::Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(
            body,
            json!({"target":"roles.chief.skills", "skill":"diagnose", "value":"always"})
        );
        assert_eq!(passkey.asked(), ["c-1"]);
        assert!(
            fake.heads()[0]
                .iter()
                .any(|(name, _)| name == "X-Yard-Assertion")
        );
    }

    #[test]
    fn choices_put_name_prefixes_before_other_matches_and_ignore_case() {
        let pack: Pack = serde_json::from_str(
            r#"{"configured":true,"version":"v1","read_at":1,"skills":[
                {"name":"code-review","description":"Review code","bytes":1},
                {"name":"reviewer","description":"Inspect","bytes":1},
                {"name":"plan","description":"Prepare a REVIEW","bytes":1},
                {"name":"review","description":"Check","bytes":1},
                {"name":"write","description":"Draft","bytes":1}
            ]}"#,
        )
        .unwrap();
        let names = |q| {
            pack.choices(q)
                .into_iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("ReViEw"),
            ["reviewer", "review", "code-review", "plan"]
        );
        assert!(names("missing").is_empty());
        assert_eq!(names("").len(), 5);
        let mut unconfigured = pack.clone();
        unconfigured.configured = false;
        assert!(unconfigured.choices("").is_empty());
    }

    #[test]
    fn reads_the_pack_index_and_distinguishes_an_unconfigured_pack() {
        let fake = Fake::console();
        let pack = get(&fake, "https://yard.example").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example/api/skills"]);
        assert!(pack.configured);
        assert_eq!(pack.read_at, Some(1796200000000));
        assert_eq!(pack.roles[0].display_name, "Chief");
        assert_eq!(pack.roles[0].skills["retired"], "always");
        assert_eq!(pack.pipelines[0].repos, ["example/app", "example/service"]);
        assert_eq!(pack.pipelines[0].nodes[0].label, "build");
        assert_eq!(pack.pipelines[0].nodes[0].skills["diagnose"], "useful");
        assert_eq!(pack.skills[0].name, "code-review");
        assert_eq!(
            pack.skills[0].description,
            "Review a change against the repo's standards and its ticket."
        );
        let empty: Pack = serde_json::from_str(
            r#"{"configured":false,"version":null,"read_at":null,"skills":[]}"#,
        )
        .unwrap();
        assert!(!empty.configured);
        assert!(empty.skills.is_empty());
    }
}
