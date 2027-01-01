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
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use yaml_rust2::YamlLoader;

use crate::config::Config;
use crate::ports::git::live::{LiveGit, TreeEntry};
use crate::ports::job_runner::SkillText;
use crate::ports::job_runner::supervise::write_atomic;
use crate::store::PostSkill;
use crate::types::Timestamp;
use crate::values::pipeline::SkillUse;
pub(crate) use crate::values::skills::{Index, Pin, Problem, Skill, SkillFile};

/// The file that makes a folder a skill.
pub(crate) const SKILL_FILE: &str = "SKILL.md";

/// How much of a `useful` skill's description a brief gives.
const DESCRIPTION_CHARS: usize = 200;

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

    /// What `skill` says, without the front matter the index was read from.
    pub(crate) fn said(&self, skill: &Skill) -> Result<String, String> {
        let bytes = self.bytes(skill_file(&skill.files)?)?;
        let text =
            String::from_utf8(bytes).map_err(|_| format!("its {SKILL_FILE} is not UTF-8 text"))?;
        Ok(below_front_matter(&text).to_string())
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

/// The most skills one post brings.
const POST_SKILLS_MAX: usize = 5;

/// What a post asking for `names` stores of each, at the version last read;
/// why it is refused otherwise.
pub(crate) fn attach(config: &Config, names: &[String]) -> Result<Vec<PostSkill>, String> {
    let names: std::collections::BTreeSet<&String> = names.iter().collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let pack = Pack::of(config).ok_or("no [skills] is set up, so a post takes no skill")?;
    if names.len() > POST_SKILLS_MAX {
        return Err(format!("a post takes at most {POST_SKILLS_MAX} skills"));
    }
    let index = pack.state().index.unwrap_or_default();
    names
        .into_iter()
        .map(|name| {
            let skill = index.skill(name).ok_or_else(|| {
                let near = index.nearest(name);
                match near.is_empty() {
                    true => format!("no skill is named {name}: the pack holds none"),
                    false => format!("no skill is named {name}; nearest: {}", near.join(", ")),
                }
            })?;
            let file = skill
                .files
                .iter()
                .find(|file| file.path == SKILL_FILE)
                .ok_or_else(|| format!("skill {name} has no {SKILL_FILE}"))?;
            Ok(PostSkill {
                name: skill.name.clone(),
                repo: pack.repo.clone(),
                version: index.version.clone(),
                blob: file.blob.clone(),
            })
        })
        .collect()
}

/// The `SKILL.md` of `skill` from the pack kept under `packs`; `None` when
/// that version cannot be read.
pub(crate) fn read_post_skill(packs: &Path, skill: &PostSkill) -> Option<String> {
    let reader = packs.join(".read");
    let bytes = LiveGit::new(&reader, &reader)
        .pack_blob(&packs.join(&skill.repo).join("pack.git"), &skill.blob)
        .ok()?;
    String::from_utf8(bytes).ok()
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

/// `text` from the line after its front matter; all of it when it has none.
fn below_front_matter(text: &str) -> &str {
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return text;
    };
    if first.trim_start_matches('\u{feff}').trim_end() != "---" {
        return text;
    }
    let mut at = first.len();
    for line in lines {
        at += line.len();
        if line.trim_end() == "---" {
            return text[at..].trim_start_matches(['\r', '\n']);
        }
    }
    text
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
