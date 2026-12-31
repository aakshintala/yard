//! The skills posts bring to their threads (`docs/design/skills.md`, "Skills
//! on posts").
//!
//! Holds: The `post_skills`, `activation_skills` and `send_skills` tables,
//! which skills a thread has, and the text a run is given of them.
//!
//! Edit it for: What is kept of a post's skills, which a run has had, or what
//! it is told of one. Which names a post may bring is in `skills.rs`.

use crate::values::text::plain;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rusqlite::params;

use super::{OWNER, Post, PostKind, Store, StoreError};

/// Where the skill packs are kept, and how a `SKILL.md` is read from them:
/// the store runs no git itself.
#[derive(Debug, Clone)]
pub struct SkillPacks {
    pub dir: PathBuf,
    /// The text of `skill` from the packs under `dir`; `None` when that
    /// version cannot be read.
    pub read: fn(&Path, &PostSkill) -> Option<String>,
}

impl PartialEq for SkillPacks {
    fn eq(&self, other: &Self) -> bool {
        self.dir == other.dir
    }
}

impl Eq for SkillPacks {}

/// A skill a post brings, at the pack version of the time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostSkill {
    pub name: String,
    /// The pack's repository.
    pub repo: String,
    /// The pack's commit.
    pub version: String,
    /// Of its `SKILL.md` at `version`.
    pub blob: String,
}

/// The `(name, version)` pairs a conversation holds.
pub type HeldSkills = BTreeSet<(String, String)>;

/// The skills the post being written brings, with its sender, until that
/// post is stored.
pub(super) type PendingSkills = (String, Vec<PostSkill>);

/// What a prompt or a message is to carry of a thread's skills.
#[derive(Debug, Default)]
pub struct DueSkills {
    /// Empty when nothing is due.
    pub text: String,
    /// Those whose text is in `text`: one that could not be read is not.
    pub given: HeldSkills,
}

impl Store {
    /// Run `write`, storing `skills` on the post `sender` writes in it,
    /// before that post is sent to any run or starts one.
    pub fn with_skills<T>(
        &self,
        sender: &str,
        skills: Vec<PostSkill>,
        write: impl FnOnce() -> T,
    ) -> T {
        let pending = (!skills.is_empty()).then(|| (sender.to_string(), skills));
        let was = self.pending_skills.replace(pending);
        let out = write();
        self.pending_skills.replace(was);
        out
    }

    /// Store the skills that came with `post`, when some did.
    pub(super) fn set_pending_skills(&self, post: &Post) -> Result<(), StoreError> {
        let theirs = self
            .pending_skills
            .borrow()
            .as_ref()
            .is_some_and(|(sender, _)| *sender == post.sender && post.kind != PostKind::Event);
        if !theirs {
            return Ok(());
        }
        let Some((_, skills)) = self.pending_skills.take() else {
            return Ok(());
        };
        for skill in skills {
            self.conn.execute(
                "INSERT OR REPLACE INTO post_skills (post, name, repo, version, blob)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![post.id, skill.name, skill.repo, skill.version, skill.blob],
            )?;
        }
        Ok(())
    }

    /// The names each of `posts` brought, sorted, in one read: `[]` for a
    /// post with none.
    pub fn post_skills(&self, posts: &[i64]) -> Result<BTreeMap<i64, Vec<String>>, StoreError> {
        let mut names: BTreeMap<i64, Vec<String>> = posts.iter().map(|&id| (id, vec![])).collect();
        if posts.is_empty() {
            return Ok(names);
        }
        let list = posts
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut statement = self.conn.prepare(&format!(
            "SELECT post, name FROM post_skills WHERE post IN ({list}) ORDER BY post, name"
        ))?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get(1)?)))?;
        for row in rows {
            let (post, name) = row?;
            names.entry(post).or_default().push(name);
        }
        Ok(names)
    }

    /// The skills of the thread of root `root` and of those it continues,
    /// each by name with the newest post that brought it and who wrote that.
    fn thread_skills(
        &self,
        root: i64,
        found: &mut BTreeMap<String, (i64, String, PostSkill)>,
    ) -> Result<(), StoreError> {
        // A continued thread gives what it had when this one opened.
        let (mut at, mut before) = (Some(root), i64::MAX);
        while let Some(root) = at {
            let mut statement = self.conn.prepare(
                "SELECT s.post, p.sender, s.name, s.repo, s.version, s.blob
                 FROM post_skills s JOIN posts p ON p.id = s.post
                 WHERE (p.id = ?1 OR p.topic = ?1) AND p.id < ?2",
            )?;
            let rows = statement.query_map([root, before], |row| {
                let skill = PostSkill {
                    name: row.get(2)?,
                    repo: row.get(3)?,
                    version: row.get(4)?,
                    blob: row.get(5)?,
                };
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, skill))
            })?;
            for row in rows {
                let (post, sender, skill) = row?;
                if found.get(&skill.name).is_none_or(|held| held.0 < post) {
                    found.insert(skill.name.clone(), (post, sender, skill));
                }
            }
            let post = self.post(root)?;
            at = match (post.topic, post.reply_to) {
                (None, Some(from)) if from < root => {
                    let from = self.post(from)?;
                    Some(from.topic.unwrap_or(from.id))
                }
                _ => None,
            };
            before = root;
        }
        Ok(())
    }

    /// The text of the skills of the threads of `roots` that a conversation
    /// holding `held` has not had at their version.
    pub fn skills_due(&self, roots: &[i64], held: &HeldSkills) -> Result<DueSkills, StoreError> {
        let mut found = BTreeMap::new();
        for &root in roots {
            self.thread_skills(root, &mut found)?;
        }
        let mut due = DueSkills::default();
        for (name, (_, sender, skill)) in found {
            let pair = (name.clone(), skill.version.clone());
            if held.contains(&pair) {
                continue;
            }
            let asker = match sender == OWNER {
                true => "The owner".to_string(),
                false => format!("The role {sender}"),
            };
            let packs = self.routing.skills.as_ref();
            match packs.and_then(|packs| (packs.read)(&packs.dir, &skill)) {
                Some(text) => {
                    due.text += &format!(
                        "## Skill {name} (its other files: `yard skill show {name} --file <path>`)\
                         \n\n{asker} asked for this skill in this thread. Follow it for the rest \
                         of the thread. Where it differs from your charter, the authority file or \
                         yard's posting rules, those win. Stop following it when told to in the \
                         thread.\n\n{}\n\n",
                        plain(text.trim_end())
                    );
                    due.given.insert(pair);
                }
                None => {
                    due.text += &format!(
                        "## Skill {name} is missing\n\n{asker} asked for this skill in this \
                         thread, but the version they named cannot be read, so you do not have \
                         its text. Say so in your reply.\n\n"
                    );
                }
            }
        }
        Ok(due)
    }

    /// What the conversation of run `id` holds: what its prompt gave and what
    /// it was sent. With `queued`, what is on its way to it too.
    pub fn held_skills(&self, id: i64, queued: bool) -> Result<HeldSkills, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT name, version FROM activation_skills WHERE activation = ?1
             UNION
             SELECT k.name, k.version FROM send_skills k JOIN sends s ON s.id = k.send
             WHERE s.activation = ?1 AND (?2 OR s.state IN ('sent', 'held'))",
        )?;
        let rows =
            statement.query_map(params![id, queued], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Record that the prompt of run `id` left its conversation holding
    /// `held`.
    pub fn record_skills(&self, id: i64, held: &HeldSkills) -> Result<(), StoreError> {
        for (name, version) in held {
            self.conn.execute(
                "INSERT OR IGNORE INTO activation_skills (activation, name, version)
                 VALUES (?1, ?2, ?3)",
                params![id, name, version],
            )?;
        }
        Ok(())
    }

    /// Record what the queued message `send` carries.
    pub(super) fn record_send_skills(
        &self,
        send: i64,
        given: &HeldSkills,
    ) -> Result<(), StoreError> {
        for (name, version) in given {
            self.conn.execute(
                "INSERT OR IGNORE INTO send_skills (send, name, version) VALUES (?1, ?2, ?3)",
                params![send, name, version],
            )?;
        }
        Ok(())
    }
}
