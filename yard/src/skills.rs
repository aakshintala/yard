//! The skills pack (`docs/design/skills.md`): the owner's one collection of
//! skills, a folder each in a GitHub repository, as yardd last read it.
//!
//! Holds: what a skill is, where the pack's clone and its index are kept, the
//! read of a new version, the search and the names nearest an unknown one.
//! Edit it for: what makes a folder a skill, or what is kept of the pack. The
//! git commands are in `src/ports/git/live/pack.rs`, the five-minute round in
//! `src/service/skills.rs`, and the words printed in `src/cli/skill.rs`.

use std::collections::BTreeMap;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use yaml_rust2::YamlLoader;

use crate::config::Config;
use crate::ports::git::live::{LiveGit, TreeEntry};
use crate::ports::job_runner::SkillText;
use crate::ports::job_runner::supervise::write_atomic;
use crate::types::Timestamp;
use crate::values::pipeline::SkillUse;

/// A file over this is listed and not served.
pub(crate) const FILE_MAX_BYTES: u64 = 256 * 1024;

/// The file that makes a folder a skill.
pub(crate) const SKILL_FILE: &str = "SKILL.md";

/// How many names an unknown one is answered with.
const NEAREST: usize = 3;

/// How much of a `useful` skill's description a brief gives.
const DESCRIPTION_CHARS: usize = 200;

/// What one job was given: the skills its node named, at the pack version
/// it started on. Kept on the job's row (`store/job_skills.rs`), so its
/// resumes and its `yard skill show` read that version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pin {
    /// The node whose names these are.
    pub(crate) node: String,
    /// The repository of the pack, whose clone holds the files.
    pub(crate) repo: String,
    /// The pack's commit; empty when the pack had not been read.
    pub(crate) version: String,
    /// In order of name.
    pub(crate) skills: Vec<PinnedSkill>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PinnedSkill {
    pub(crate) always: bool,
    pub(crate) skill: Skill,
}

impl Pin {
    /// The skills of `named` that `index` holds, and the names it does not.
    /// With no pack read yet, every name is missing.
    pub(crate) fn of(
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

    /// The pack as this job may read it.
    pub(crate) fn index(&self) -> Index {
        Index {
            version: self.version.clone(),
            skills: self.skills.iter().map(|held| held.skill.clone()).collect(),
            problems: Vec::new(),
        }
    }
}

/// Where the pack of the repo in `[skills]` is kept. Each repo has its own
/// folder, so a change of `repo` never serves the old one's skills.
pub(crate) struct Pack {
    pub(crate) repo: String,
    /// The `skills` folder of the state directory, which holds git's config.
    root: PathBuf,
    dir: PathBuf,
}

/// What `pack.json` holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct State {
    /// The newest version read; `None` before the first.
    pub(crate) index: Option<Index>,
    /// The last fetch that worked.
    pub(crate) read_at: Option<Timestamp>,
    /// Set from the first failed fetch until one works.
    pub(crate) failing: Option<Failing>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Failing {
    pub(crate) since: Timestamp,
    pub(crate) why: String,
    /// Whether the role in `alerts.host` was told.
    pub(crate) alerted: bool,
}

/// One version of the pack.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Index {
    /// The commit.
    pub(crate) version: String,
    /// In order of name.
    pub(crate) skills: Vec<Skill>,
    pub(crate) problems: Vec<Problem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Skill {
    pub(crate) name: String,
    /// On one line.
    pub(crate) description: String,
    /// Of its `SKILL.md`: what loading it costs.
    pub(crate) size: u64,
    pub(crate) files: Vec<SkillFile>,
}

/// A file of a skill, at any depth of its folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SkillFile {
    /// From the skill's folder.
    pub(crate) path: String,
    /// As git writes it.
    pub(crate) mode: String,
    pub(crate) size: u64,
    pub(crate) blob: String,
}

/// A folder left out of the pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Problem {
    pub(crate) folder: String,
    pub(crate) problem: String,
}

impl SkillFile {
    /// Why its bytes are not handed over, if they are not.
    pub(crate) fn withheld(&self) -> Option<&'static str> {
        match self.mode.as_str() {
            "120000" => Some("a link, which is not followed"),
            "160000" => Some("another repository, which is not read"),
            _ if self.size > FILE_MAX_BYTES => Some("over 256 KB"),
            _ => None,
        }
    }
}

impl Index {
    pub(crate) fn skill(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|skill| skill.name == name)
    }

    /// The skills whose name or description holds every one of `words`,
    /// ignoring case.
    pub(crate) fn search(&self, words: &[String]) -> Vec<&Skill> {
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
    pub(crate) fn nearest(&self, name: &str) -> Vec<&str> {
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

impl Pack {
    /// The pack `config` names; `None` with no `[skills]`.
    pub(crate) fn of(config: &Config) -> Option<Pack> {
        Some(Pack::at(config, &config.skills.as_ref()?.repo))
    }

    /// The pack of `repo`, which a pin may name after `[skills]` has moved on.
    pub(crate) fn at(config: &Config, repo: &str) -> Pack {
        let root = config.jobs.state.join("skills");
        Pack {
            dir: root.join(repo),
            root,
            repo: repo.to_string(),
        }
    }

    /// What was last read. A missing or unreadable file is a pack not read
    /// yet: the next round writes it again.
    pub(crate) fn state(&self) -> State {
        std::fs::read_to_string(self.dir.join("pack.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// The git adapter the round fetches with. Its config, kept with the
    /// pack, names the credential helper.
    pub(crate) fn git(&self) -> LiveGit {
        LiveGit::new(&self.root, &self.root)
    }

    /// The git adapter a command reads a file with, which signs in nowhere.
    /// Each adapter writes its own config before every git process, so this
    /// one's is a file apart: a read during a fetch must not take the
    /// fetch's helper away. No GitHub owner's name starts with a dot.
    fn reader(&self) -> LiveGit {
        let root = self.root.join(".read");
        LiveGit::new(&root, &root)
    }

    /// Read the default branch once. `source` gives the git to fetch with
    /// and the address. A failure keeps the last version and is recorded.
    pub(crate) fn refresh(
        &self,
        source: impl FnOnce() -> Result<(LiveGit, String), String>,
        now: Timestamp,
    ) -> Result<State, String> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|error| format!("{}: {error}", self.dir.display()))?;
        let mut state = self.state();
        match source().and_then(|(git, url)| self.read(&git, &url, state.index.as_ref())) {
            Ok(index) => {
                state = State {
                    index: index.or(state.index),
                    read_at: Some(now),
                    failing: None,
                }
            }
            Err(why) => match &mut state.failing {
                Some(failing) => failing.why = why,
                None => {
                    state.failing = Some(Failing {
                        since: now,
                        why,
                        alerted: false,
                    })
                }
            },
        }
        self.keep(&state)?;
        Ok(state)
    }

    /// Record that the role in `alerts.host` was told of this failure.
    pub(crate) fn alerted(&self, mut state: State) -> Result<(), String> {
        if let Some(failing) = &mut state.failing {
            failing.alerted = true;
        }
        self.keep(&state)
    }

    /// The bytes of a file the index lists.
    pub(crate) fn bytes(&self, file: &SkillFile) -> Result<Vec<u8>, String> {
        self.reader()
            .pack_blob(&self.clone_dir(), &file.blob)
            .map_err(|error| error.to_string())
    }

    /// What a brief is given of `pin`. An `always` skill whose text cannot
    /// be read is named as a `useful` one, so the job can still open it.
    pub(crate) fn text(&self, pin: &Pin) -> SkillText {
        let mut text = SkillText::default();
        for held in &pin.skills {
            let skill = &held.skill;
            let file = skill.files.iter().find(|file| file.path == SKILL_FILE);
            let full = file
                .filter(|_| held.always)
                .and_then(|file| self.bytes(file).ok())
                .and_then(|bytes| String::from_utf8(bytes).ok());
            let (how, said) = match full {
                Some(full) => (SkillUse::Always, full),
                None => (
                    SkillUse::Useful,
                    skill.description.chars().take(DESCRIPTION_CHARS).collect(),
                ),
            };
            text.skills.push((skill.name.clone(), how, said));
        }
        text
    }

    fn clone_dir(&self) -> PathBuf {
        self.dir.join("pack.git")
    }

    fn keep(&self, state: &State) -> Result<(), String> {
        let path = self.dir.join("pack.json");
        let text = serde_json::to_string(state).map_err(|error| error.to_string())?;
        write_atomic(&path, &text).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Fetch, and index the commit unless `held` is of it already.
    fn read(
        &self,
        git: &LiveGit,
        url: &str,
        held: Option<&Index>,
    ) -> Result<Option<Index>, String> {
        let bare = self.clone_dir();
        let version = git
            .fetch_pack(&bare, url)
            .map_err(|error| error.to_string())?;
        if held.is_some_and(|index| index.version == version) {
            return Ok(None);
        }
        let entries = git
            .pack_tree(&bare, &version)
            .map_err(|error| error.to_string())?;
        let mut index = Index {
            version,
            ..Index::default()
        };
        for (folder, files) in folders(entries) {
            let text = match skill_file(&files) {
                Ok(file) => git
                    .pack_blob(&bare, &file.blob)
                    .map_err(|error| error.to_string())
                    .map(Ok)?,
                Err(problem) => Err(problem),
            };
            match text.and_then(|bytes| described(&folder, bytes)) {
                Ok((description, size)) => index.skills.push(Skill {
                    name: folder,
                    description,
                    size,
                    files,
                }),
                Err(problem) => index.problems.push(Problem { folder, problem }),
            }
        }
        Ok(Some(index))
    }
}

/// The names in the pack as last read, for a brief; `None` with no
/// `[skills]`.
pub(crate) fn names(config: &Config) -> Option<Vec<String>> {
    let index = Pack::of(config)?.state().index.unwrap_or_default();
    Some(index.skills.into_iter().map(|skill| skill.name).collect())
}

/// The files of each folder at the root. A plain file there is no skill and
/// is passed over; a link there is a folder with nothing to read.
fn folders(entries: Vec<TreeEntry>) -> BTreeMap<String, Vec<SkillFile>> {
    let mut folders: BTreeMap<String, Vec<SkillFile>> = BTreeMap::new();
    for entry in entries {
        let (folder, path) = match entry.path.split_once('/') {
            Some((folder, path)) => (folder.to_string(), path.to_string()),
            None if entry.mode.starts_with("100") => continue,
            None => (entry.path, String::new()),
        };
        folders.entry(folder).or_default().push(SkillFile {
            path,
            mode: entry.mode,
            size: entry.size.unwrap_or(0),
            blob: entry.blob,
        });
    }
    folders
}

fn skill_file(files: &[SkillFile]) -> Result<&SkillFile, String> {
    if let [only] = files
        && only.path.is_empty()
        && let Some(why) = only.withheld()
    {
        return Err(format!("it is {why}"));
    }
    let file = files
        .iter()
        .find(|file| file.path == SKILL_FILE)
        .ok_or_else(|| format!("it has no {SKILL_FILE}"))?;
    match file.withheld() {
        Some(why) => Err(format!("its {SKILL_FILE} is {why}")),
        None => Ok(file),
    }
}

/// The description in the front matter of a `SKILL.md`, and the file's size.
fn described(folder: &str, bytes: Vec<u8>) -> Result<(String, u64), String> {
    let size = bytes.len() as u64;
    let text =
        String::from_utf8(bytes).map_err(|_| format!("its {SKILL_FILE} is not UTF-8 text"))?;
    let front = front_matter(&text)
        .ok_or_else(|| format!("its {SKILL_FILE} has no front matter between --- lines"))?;
    let front = YamlLoader::load_from_str(&front)
        .map_err(|error| format!("its {SKILL_FILE} front matter does not parse: {error}"))?;
    let field = |name: &str| {
        let value = front.first().and_then(|front| front[name].as_str());
        let value = value.unwrap_or_default().split_whitespace();
        let value = value.collect::<Vec<_>>().join(" ");
        match value.is_empty() {
            true => Err(format!("its {SKILL_FILE} front matter has no {name}")),
            false => Ok(value),
        }
    };
    let name = field("name")?;
    if name != folder {
        return Err(format!("its {SKILL_FILE} names it {name:?}"));
    }
    Ok((field("description")?, size))
}

fn front_matter(text: &str) -> Option<String> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut front = Vec::new();
    for line in lines {
        if line.trim_end() == "---" {
            return Some(front.join("\n"));
        }
        front.push(line);
    }
    None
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
