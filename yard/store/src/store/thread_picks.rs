//! The owner's model and effort pick of a thread, and the models the
//! console shows for one (`docs/design/console-api.md`, "Model picks").
//!
//! Holds: The `thread_picks` table, the recorded models read for it, and
//! what a running run of a covered thread is compared with its pick by.
//!
//! Edit it for: What is kept of a pick, or when a live run's model differs
//! from it. What a pick may be and what the console shows are in
//! `service/console/picks.rs`; which model a run starts on is in
//! `activations/wake_model.rs`.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Post, Store, StoreError};
use crate::values::model_name::model_id;

/// What a run of a covered owner thread was started with: the recorded model
/// each pick named then.
#[derive(Debug, Serialize, Deserialize)]
pub struct RunPicks {
    pub opus: String,
    /// The role's own model; absent on runs recorded before separate Opus entries.
    #[serde(default)]
    pub normal: Option<String>,
    pub haiku: Option<String>,
    pub sonnet: Option<String>,
    /// What `auto` gave for a thread that had not run on the normal model.
    pub auto: String,
    /// The run started on a model the owner picked.
    pub picked: bool,
}

/// The `(model, effort)` pick a write gives, until its post is stored.
pub(super) type PendingPick = Box<(Option<String>, Option<String>)>;

/// `recorded` at the picked `effort`: an entry with none takes no pick.
fn at_effort(recorded: &str, effort: &str) -> String {
    let id = model_id(recorded);
    match effort != "auto" && id != recorded {
        true => format!("{id}:{effort}"),
        false => recorded.to_string(),
    }
}

impl Store {
    /// The `(model, effort)` pick of the thread of root `root`.
    pub fn thread_pick(&self, root: i64) -> Result<(String, String), StoreError> {
        let pick = self
            .conn
            .query_row(
                "SELECT model, effort FROM thread_picks WHERE root = ?1",
                [root],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(pick.unwrap_or_else(|| ("auto".into(), "auto".into())))
    }

    /// Set the picks given on the thread of root `root`; one left out stays.
    pub fn set_thread_pick(
        &self,
        root: i64,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO thread_picks (root, model, effort)
             VALUES (?1, coalesce(?2, 'auto'), coalesce(?3, 'auto'))
             ON CONFLICT (root) DO UPDATE
                 SET model = coalesce(?2, model), effort = coalesce(?3, effort)",
            params![root, model, effort],
        )?;
        Ok(())
    }

    /// Run `write`, storing `pick`, a `(model, effort)` pick the owner's
    /// post in it gives, before the post is sent to any running run.
    pub fn with_pick<T>(
        &self,
        model: Option<String>,
        effort: Option<String>,
        write: impl FnOnce() -> T,
    ) -> T {
        let was = self.pending_pick.replace(Some(Box::new((model, effort))));
        let out = write();
        self.pending_pick.replace(was);
        out
    }

    /// Store the pick that came with `post`, when one did.
    pub(super) fn set_pending_pick(&self, post: &Post) -> Result<(), StoreError> {
        let Some(pick) = self.pending_pick.borrow().clone() else {
            return Ok(());
        };
        let (model, effort) = *pick;
        if (model.is_some() || effort.is_some())
            && let Some(root) = self.owner_thread_root(post.id)?
        {
            self.set_thread_pick(root, model.as_deref(), effort.as_deref())?;
        }
        Ok(())
    }

    /// Record what run `id` of a covered thread was started with.
    pub fn set_run_picks(&self, id: i64, picks: &RunPicks) -> Result<(), StoreError> {
        let picks = serde_json::to_string(picks)?;
        self.conn.execute(
            "UPDATE activations SET picks = ?2 WHERE id = ?1",
            params![id, picks],
        )?;
        Ok(())
    }

    /// What run `id` was started with, when it is in a covered thread.
    pub fn run_picks(&self, id: i64) -> Result<Option<RunPicks>, StoreError> {
        let picks: Option<String> =
            self.conn
                .query_row("SELECT picks FROM activations WHERE id = ?1", [id], |row| {
                    row.get(0)
                })?;
        Ok(picks.and_then(|picks| serde_json::from_str(&picks).ok()))
    }

    /// Whether run `id` started on a model the owner picked. Its trouble
    /// and its hand-up go by this: a pick changed since is for later runs.
    pub fn run_picked(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self.run_picks(id)?.is_some_and(|picks| picks.picked))
    }

    /// Whether `post`, sent to running run `id`, is the owner's message in
    /// its covered thread and the thread's pick is no longer what the run is
    /// on, or an earlier message said so: one run on the pick takes it.
    pub(super) fn repicks(&self, id: i64, post: &Post) -> Result<bool, StoreError> {
        let (Some(picks), Some(root)) = (self.run_picks(id)?, self.owner_thread_of(id)?) else {
            return Ok(false);
        };
        if !self.owners_own(post)? || self.owner_thread_root(post.id)? != Some(root) {
            return Ok(false);
        }
        if self.hand_over(id)?.repick {
            return Ok(true);
        }
        let row = self.activation(id)?;
        let (model, effort) = self.thread_pick(root)?;
        let auto = || -> Result<String, StoreError> {
            let normal =
                self.thread_ran_normal(&row.role, root)? || self.thread_moved(&row.role, root)?;
            Ok(match normal {
                true => picks.normal.clone().unwrap_or_else(|| picks.opus.clone()),
                false => picks.auto.clone(),
            })
        };
        // A run that started on `auto` and is still on it had no model
        // picked away from it: a move during the run is not a change.
        if model == "auto" && !picks.picked {
            let on = |base: &String| row.model == Some(at_effort(base, &effort));
            let normal = picks.normal.as_ref().unwrap_or(&picks.opus);
            return Ok(!on(&picks.auto) && !on(normal));
        }
        let base = match model.as_str() {
            "auto" => auto()?,
            "haiku" => picks
                .haiku
                .clone()
                .unwrap_or_else(|| picks.normal.clone().unwrap_or_else(|| picks.opus.clone())),
            "sonnet" => picks
                .sonnet
                .clone()
                .unwrap_or_else(|| picks.normal.clone().unwrap_or_else(|| picks.opus.clone())),
            _ => picks.opus.clone(),
        };
        Ok(row.model != Some(at_effort(&base, &effort)))
    }

    /// The recorded model of the run that wrote post `id`, when one is
    /// stored.
    pub fn post_model(&self, id: i64) -> Result<Option<String>, StoreError> {
        let model = self
            .conn
            .query_row(
                "SELECT a.model FROM posts p JOIN activations a ON a.id = p.activation
                 WHERE p.id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(model.flatten())
    }
}
