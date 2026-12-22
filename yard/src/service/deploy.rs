//! What the updater on yardd's own host says of a deploy, and what yardd
//! does on it (docs/design/worker.md, section 9a). Until the updater's
//! result file says the build is kept, the deploy is unconfirmed
//! ([`Store::unconfirmed_deploy`]) and yardd only answers.
//!
//! Holds: the reader of the result file, the check each dispatcher tick
//! makes of it, which confirms the deploy, ends it or goes on waiting, and
//! what the chief is told.
//!
//! Edit it for: What yardd reads of the updater's result, or does on it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Deserializer};

use crate::ports::job_runner::remote::Workers;
use crate::service::deploy_pick::running_build;
use crate::store::{Deploy, NewPost, OWNER, PostKind, Store, StoreError, YARDD, format_stamp};
use crate::types::Timestamp;

/// Where the updater (`deploy/yard-update.py`) writes the state of the
/// request it last took.
pub const RESULT_FILE: &str = "/var/lib/yard-update/result.json";

/// How long after yardd first found a deploy unconfirmed it tells the chief
/// that no end has come: past the updater's own 15 minutes.
const TELL_AFTER: Duration = Duration::from_secs(20 * 60);

/// How long a refusal of another request must stay in the file before the
/// chief is told. The yardd that has just asked for an install still finds
/// the answer to the request before it.
const STALE_FOR: Duration = Duration::from_secs(60);

/// The updater's result file. The updater writes every field each time, with
/// null for one it has no value for, so a file that lacks one is not a whole
/// result and is not read as one.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct UpdateResult {
    /// The request it answers; `None` when the updater could read none.
    #[serde(deserialize_with = "present")]
    id: Option<String>,
    #[serde(deserialize_with = "present")]
    action: Option<String>,
    /// Only checked to be there.
    #[serde(rename = "commit", deserialize_with = "present")]
    _commit: Option<String>,
    outcome: String,
    #[serde(deserialize_with = "present")]
    reason: Option<String>,
    /// The full commit of the build now installed.
    #[serde(deserialize_with = "present")]
    running: Option<String>,
    /// Between which times the new yardd ran unconfirmed, in unix seconds;
    /// `None` when it never started.
    #[serde(deserialize_with = "present")]
    from: Option<i64>,
    #[serde(deserialize_with = "present")]
    to: Option<i64>,
}

/// A field that may be null but not absent: serde reads an absent `Option`
/// as `None` only when the field names no function of its own.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

/// Read the updater's result. A file that is missing, unreadable, half
/// written or without one of the fields is an error, and says nothing of the
/// deploy.
fn read(path: &Path) -> Result<UpdateResult, String> {
    let text = std::fs::read(path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&text).map_err(|error| error.to_string())
}

/// What a result means for the unconfirmed deploy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// The build is kept.
    Kept,
    /// The old build and the store's copy are back.
    Restored,
    /// Nothing was changed: the deploy's install was refused on this build.
    Refused,
    /// The deploy's install was refused, and another build is installed than
    /// the one that reads this.
    OtherBuild,
    /// A refusal of a request that is not the deploy's last.
    OtherRequest,
    /// No end yet.
    Waiting,
}

/// What `result` means for `deploy`, read by a yardd of `build`. The file
/// keeps an old answer until the updater takes a new request, so an answer
/// to another deploy, or `installed` for a request made before the last one
/// recorded, ends nothing.
fn verdict(result: &UpdateResult, deploy: &Deploy, build: Option<&str>) -> Verdict {
    let counter = result
        .id
        .as_deref()
        .and_then(|id| id.strip_prefix(&deploy.name())?.strip_prefix('-'))
        .and_then(|counter| counter.parse::<i64>().ok());
    let action = result.action.as_deref();
    match (result.outcome.as_str(), counter) {
        ("installed", Some(counter)) if counter >= deploy.request => Verdict::Kept,
        // Any request of the deploy: after a refused `keep` the updater's own
        // undo answers the install.
        ("restored", Some(_)) => Verdict::Restored,
        // The updater undoes the install itself, and then says `restored`.
        ("refused", Some(_)) if matches!(action, Some("keep" | "undo")) => Verdict::Waiting,
        ("refused", Some(counter))
            if counter == deploy.request && matches!(action, Some("install" | "previous")) =>
        {
            let own = result
                .running
                .as_deref()
                .zip(build)
                .is_some_and(|(running, build)| running.starts_with(build));
            if own {
                Verdict::Refused
            } else {
                Verdict::OtherBuild
            }
        }
        ("refused", _) => Verdict::OtherRequest,
        _ => Verdict::Waiting,
    }
}

/// yardd's watch of the updater's result while a deploy is unconfirmed.
pub struct Watch {
    path: PathBuf,
    /// The build this yardd is of ([`running_build`]).
    build: Option<String>,
    held: Option<Held>,
}

/// A deploy this yardd found unconfirmed, with times on the clock that never
/// steps back.
struct Held {
    deploy: i64,
    since: Duration,
    /// Since when the file has held a refusal of another request.
    other: Option<Duration>,
}

impl Watch {
    /// A watch of the result file at `path`.
    pub fn new(path: PathBuf) -> Watch {
        Watch {
            path,
            build: running_build().map(str::to_string),
            held: None,
        }
    }

    /// The same watch, by a yardd of `build`.
    #[cfg(test)]
    pub(crate) fn of_build(mut self, build: &str) -> Watch {
        self.build = Some(build.to_string());
        self
    }

    /// The deploy that is still not confirmed, by name, once the updater's
    /// result has been read and acted on: a kept build confirms the deploy,
    /// a restored store or a refused install ends it, and then nothing is
    /// held any more. What needs `chief` is told them, or the owner when
    /// the config names none, once. With no such deploy the file is not
    /// read.
    pub fn check(
        &mut self,
        store: &Store,
        workers: &Workers,
        chief: Option<&str>,
        now: Duration,
    ) -> Result<Option<String>, StoreError> {
        let Some(name) = store.unconfirmed_deploy()? else {
            self.held = None;
            return Ok(None);
        };
        let Some(deploy) = store.deploy()?.filter(|deploy| deploy.name() == name) else {
            return Ok(None);
        };
        let to = chief.unwrap_or(OWNER);
        let read = read(&self.path);
        let verdict = read.as_ref().map_or(Verdict::Waiting, |result| {
            verdict(result, &deploy, self.build.as_deref())
        });
        if self
            .held
            .as_ref()
            .is_none_or(|held| held.deploy != deploy.id)
        {
            self.held = Some(Held {
                deploy: deploy.id,
                since: now,
                other: None,
            });
        }
        let Some(held) = self.held.as_mut() else {
            return Ok(Some(name));
        };
        held.other = match verdict {
            Verdict::OtherRequest => held.other.or(Some(now)),
            _ => None,
        };

        // Confirming or ending the deploy revokes the tokens whose
        // replacement came into use meanwhile, so the links held on them
        // close with it.
        let end = |outcome: &str, body: String| {
            workers.revoking(|| {
                store.atomically(|| {
                    if store.end_deploy(deploy.id, outcome)? {
                        alert(store, to, body)?;
                    }
                    Ok::<_, StoreError>(())
                })
            })
        };
        match (verdict, &read) {
            (Verdict::Kept, _) => {
                workers.revoking(|| store.confirm_deploy(deploy.id))?;
                eprintln!("yardd: {name} is confirmed: work goes on");
            }
            (Verdict::Restored, Ok(result)) => {
                end("rolled back", rolled_back(&deploy, result))?;
                eprintln!("yardd: {name} was rolled back: work goes on");
            }
            (Verdict::Refused, Ok(result)) => {
                end("failed", refused(&deploy, result))?;
                eprintln!("yardd: {name} was refused: work goes on");
            }
            _ => {
                let due = verdict == Verdict::OtherBuild
                    || held
                        .other
                        .is_some_and(|since| now.saturating_sub(since) >= STALE_FOR)
                    || now.saturating_sub(held.since) >= TELL_AFTER;
                if due {
                    let body = stuck(&deploy, &read, self.build.as_deref());
                    store.atomically(|| {
                        if store.tell_deploy(deploy.id)? {
                            alert(store, to, body)?;
                        }
                        Ok::<_, StoreError>(())
                    })?;
                }
                return Ok(Some(name));
            }
        }
        store.unconfirmed_deploy()
    }
}

fn alert(store: &Store, to: &str, body: String) -> Result<(), StoreError> {
    store.new_post(&NewPost {
        sender: YARDD.to_string(),
        addressee: Some(to.to_string()),
        kind: PostKind::Alert,
        ticket: None,
        reply_to: None,
        body,
    })?;
    Ok(())
}

/// The updater's reason, as a line of its own.
fn reason(result: &UpdateResult) -> String {
    match result.reason.as_deref().map(str::trim) {
        Some(reason) if !reason.is_empty() => format!("The updater's reason: {reason}"),
        _ => "The updater gave no reason.".to_string(),
    }
}

// Each post below is fitted to the one template (console-api.md): three
// lines of 100 characters show, and what is over goes to its detail. So the
// lines that need the reader come first.

/// The post on a restored store.
fn rolled_back(deploy: &Deploy, result: &UpdateResult) -> String {
    let at = |seconds: i64| format_stamp(Timestamp(seconds.saturating_mul(1000)));
    let lost = match (result.from, result.to) {
        (None, _) => "The new yardd never started, so no post or command was lost.".to_string(),
        (Some(from), to) => format!(
            "Lost: posts and commands from {} to {}. Senders must check.",
            at(from),
            to.map_or("the restore".to_string(), at),
        ),
    };
    format!(
        "{} was rolled back\n\n{lost}\n\n\
         The old build, store and caps are back, and work goes on.\n\n{}\n\n\
         It was a deploy of {}.",
        deploy.name(),
        reason(result),
        deploy.commit,
    )
}

/// The post on an install refused with nothing changed.
fn refused(deploy: &Deploy, result: &UpdateResult) -> String {
    format!(
        "{} failed: the updater refused it\n\n{}\n\n\
         yardd's build is unchanged, the caps are back, and work goes on.\n\n\
         It was a deploy of {}.",
        deploy.name(),
        reason(result),
        deploy.commit,
    )
}

/// The post on a deploy that yardd cannot end by itself.
fn stuck(deploy: &Deploy, read: &Result<UpdateResult, String>, build: Option<&str>) -> String {
    let said = match read {
        Err(error) => format!("The updater's result file cannot be read: {error}"),
        Ok(result) => format!(
            "The updater's result is `{}` for {}, with build {} installed.\n\n\
             This yardd is build {}, and the deploy's last request is {}.\n\n{}",
            result.outcome,
            result.id.as_deref().unwrap_or("no request"),
            result.running.as_deref().unwrap_or("(unknown)"),
            build.unwrap_or("(unknown)"),
            deploy.request_id(),
            reason(result),
        ),
    };
    format!(
        "{} is not confirmed, and yardd cannot end it\n\n\
         Until it ends, yardd starts no work and writes nothing to GitHub.\n\n\
         Check the updater on yardd's host; `yard deploy stop` ends the deploy.\n\n{said}",
        deploy.name(),
    )
}

#[cfg(test)]
mod tests;
