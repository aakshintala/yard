//! What the skills pack holds and what one job is pinned to
//! (`docs/design/skills.md`).
//!
//! Holds: the index of one version of the pack, a job's `Pin`, and the pure
//! reads of both. Edit it for: what is kept of a skill or of a job's skills.
//! Reading the pack and its clone is `yard/src/skills.rs`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::pipeline::SkillUse;

/// A file over this is listed and not served.
pub const FILE_MAX_BYTES: u64 = 256 * 1024;

/// How many names an unknown one is answered with.
const NEAREST: usize = 3;

/// What one job was given: the skills its node named, at the pack version
/// it started on. Kept on the job's row (the store's `job_skills.rs`), so its
/// resumes and its `yard skill show` read that version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    /// The node whose names these are.
    pub node: String,
    /// The repository of the pack, whose clone holds the files.
    pub repo: String,
    /// The pack's commit; empty when the pack had not been read.
    pub version: String,
    /// In order of name.
    pub skills: Vec<PinnedSkill>,
    /// A role may read the whole pack, not only the skills in its brief.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<Index>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedSkill {
    pub always: bool,
    pub skill: Skill,
}

impl Pin {
    /// The skills of `named` that `index` holds, and the names it does not.
    /// With no pack read yet, every name is missing.
    pub fn of(
        repo: &str,
        node: &str,
        named: &BTreeMap<String, SkillUse>,
        index: Option<&Index>,
    ) -> (Pin, Vec<String>) {
        let mut pin = Pin {
            node: node.to_string(),
            repo: repo.to_string(),
            version: index.map(|index| index.version.clone()).unwrap_or_default(),
            skills: Vec::new(),
            pack: None,
        };
        let mut missing = Vec::new();
        for (name, how) in named {
            match index.and_then(|index| index.skill(name)) {
                Some(skill) => pin.skills.push(PinnedSkill {
                    always: *how == SkillUse::Always,
                    skill: skill.clone(),
                }),
                None => missing.push(name.clone()),
            }
        }
        (pin, missing)
    }

    /// Pin a role's selected skills while retaining access to the whole pack.
    pub fn for_role(
        repo: &str,
        role: &str,
        named: &BTreeMap<String, SkillUse>,
        index: Option<&Index>,
    ) -> (Pin, Vec<String>) {
        let (mut pin, missing) = Self::of(repo, role, named, index);
        pin.pack = Some(index.cloned().unwrap_or_default());
        (pin, missing)
    }

    /// The pack as this run may read it.
    pub fn index(&self) -> Index {
        if let Some(index) = &self.pack {
            return index.clone();
        }
        Index {
            version: self.version.clone(),
            skills: self.skills.iter().map(|held| held.skill.clone()).collect(),
            problems: Vec::new(),
        }
    }
}

/// One version of the pack.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    /// The commit.
    pub version: String,
    /// In order of name.
    pub skills: Vec<Skill>,
    pub problems: Vec<Problem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    /// On one line.
    pub description: String,
    /// Of its `SKILL.md`: what loading it costs.
    pub size: u64,
    pub files: Vec<SkillFile>,
}

/// A file of a skill, at any depth of its folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillFile {
    /// From the skill's folder.
    pub path: String,
    /// As git writes it.
    pub mode: String,
    pub size: u64,
    pub blob: String,
}

/// A folder left out of the pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub folder: String,
    pub problem: String,
}

impl SkillFile {
    /// Why its bytes are not handed over, if they are not.
    pub fn withheld(&self) -> Option<&'static str> {
        match self.mode.as_str() {
            "120000" => Some("a link, which is not followed"),
            "160000" => Some("another repository, which is not read"),
            _ if self.size > FILE_MAX_BYTES => Some("over 256 KB"),
            _ => None,
        }
    }
}

impl Index {
    pub fn skill(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|skill| skill.name == name)
    }

    /// The skills whose name or description holds every one of `words`,
    /// ignoring case.
    pub fn search(&self, words: &[String]) -> Vec<&Skill> {
        let words: Vec<String> = words
            .iter()
            .flat_map(|word| word.split_whitespace())
            .map(str::to_lowercase)
            .collect();
        self.skills
            .iter()
            .filter(|skill| {
                let name = skill.name.to_lowercase();
                let description = skill.description.to_lowercase();
                words
                    .iter()
                    .all(|word| name.contains(word) || description.contains(word))
            })
            .collect()
    }

    /// The names nearest `name`, the closest first.
    pub fn nearest(&self, name: &str) -> Vec<&str> {
        let wanted = name.to_lowercase();
        let mut names: Vec<(usize, &str)> = self
            .skills
            .iter()
            .map(|skill| {
                let held = skill.name.to_lowercase();
                let part = !wanted.is_empty() && (held.contains(&wanted) || wanted.contains(&held));
                let far = if part { 0 } else { distance(&wanted, &held) };
                (far, skill.name.as_str())
            })
            .collect();
        names.sort();
        names
            .into_iter()
            .take(NEAREST)
            .map(|(_, name)| name)
            .collect()
    }
}

/// How many letters to add, drop or change to make `a` into `b`.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let changed = diagonal + usize::from(x != *y);
            diagonal = row[j + 1];
            row[j + 1] = changed.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
