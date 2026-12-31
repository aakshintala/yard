//! The files through which `yardd` and a lane host's worker use the update
//! helper on their own host (`deploy/yard-update.py`; docs/design/worker.md,
//! section 9a): one request put in place by rename, one result read back.
//!
//! Holds: a request, a result, the wait for one, and what an order of
//! yardd's asks the helper for next, which both sides read the same way. Of
//! the helper's own `state.json`, only the build it would put back.
//!
//! Edit it for: The helper's contract. A request carries a GitHub token, so
//! nothing here prints one.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};

use crate::ports::job_runner::LaneToken;

/// The helper's folder on every host.
pub(crate) const ROOT: &str = "/var/lib/yard-update";

/// The helper's reason for refusing a `previous` whose commit its
/// `state.json` does not name as the build before: the one refusal that a
/// `fetch` and an `install` may mend.
pub(crate) const NOT_THE_PREVIOUS: &str = "that is not the build before this one";

/// The helper's reason for refusing a `fetch` of a build it still holds and
/// would install.
pub(crate) const ALREADY_STAGED: &str = "build already staged";

/// The outcome a worker reports for an order its helper never answered. The
/// helper itself writes no such outcome.
pub(crate) const UNANSWERED: &str = "unanswered";

/// What a request asks of the helper, with exactly the fields it takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum Action {
    /// Download and check the build of `commit`; change nothing installed.
    Fetch { commit: String, token: LaneToken },
    /// Fetch from the public release source; older helpers refuse this action.
    FetchRelease { commit: String },
    /// Install a build fetched before.
    Install {
        commit: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        review_left_out: bool,
    },
    /// Put back the build before this one, which must be `commit`.
    Previous {
        commit: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        review_left_out: bool,
    },
    /// End an install on yardd's host: the new build stays.
    Keep,
    /// End an install on yardd's host: the old build and store come back.
    Undo,
}

/// `request.json`.
#[derive(Serialize)]
struct Request<'a> {
    id: &'a str,
    #[serde(flatten)]
    action: &'a Action,
}

/// The helper's result file. The helper writes every field each time, with
/// null for one it has no value for, so a file that lacks one is not a whole
/// result and is not read as one. A worker's `register` carries it to a yardd
/// of another build: a field added here must be optional.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The request it answers; `None` when the helper could read none.
    #[serde(deserialize_with = "present")]
    pub(crate) id: Option<String>,
    #[serde(deserialize_with = "present")]
    pub(crate) action: Option<String>,
    #[serde(deserialize_with = "present")]
    pub(crate) commit: Option<String>,
    pub(crate) outcome: String,
    #[serde(deserialize_with = "present")]
    pub(crate) reason: Option<String>,
    /// The full commit of the build now installed.
    #[serde(deserialize_with = "present")]
    pub(crate) running: Option<String>,
    /// Between which times a new yardd ran unconfirmed, in unix seconds;
    /// `None` when it never started.
    #[serde(deserialize_with = "present")]
    pub(crate) from: Option<i64>,
    #[serde(deserialize_with = "present")]
    pub(crate) to: Option<i64>,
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

impl Answer {
    fn answers(&self, id: &str) -> bool {
        self.id.as_deref() == Some(id)
    }

    /// The helper's reason in words.
    pub(crate) fn why(&self) -> &str {
        match self.reason.as_deref().map(str::trim) {
            Some(reason) if !reason.is_empty() => reason,
            _ => "it gave no reason",
        }
    }
}

/// What yardd may order of a lane host's helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OrderKind {
    Fetch,
    FetchRelease,
    Install,
    Previous,
    PreviousRelease,
}

/// One order of yardd's to a lane host's worker, for its helper. The worker
/// carries it out as one or more requests; the same order given again is not
/// run again, and yields the answer it ended with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateOrder {
    /// The id of its first request. A `previous` that falls back adds
    /// `-fetch` and `-install` to it.
    pub(crate) id: String,
    pub(crate) action: OrderKind,
    /// The full commit of the build.
    pub(crate) commit: String,
    /// The read-only GitHub token a `fetch` needs, and a `previous` for its
    /// fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) token: Option<LaneToken>,
    /// The review worker was explicitly excluded from this deploy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub review_left_out: bool,
}

impl UpdateOrder {
    /// The request to make now that the helper's last answer is `last`, by
    /// id; `None` when that answer ends the order. An error is an order that
    /// cannot go on.
    ///
    /// The rule of worker.md, section 9a: a `previous` refused because
    /// another build is the one before is followed by a `fetch` and an
    /// `install` of the commit. Any other refusal ends the order.
    pub(crate) fn next(&self, last: Option<&Answer>) -> Result<Option<(String, Action)>, String> {
        let commit = self.commit.clone();
        let fetch = |id: String| {
            if matches!(
                self.action,
                OrderKind::FetchRelease | OrderKind::PreviousRelease
            ) {
                Ok(Some((
                    id,
                    Action::FetchRelease {
                        commit: self.commit.clone(),
                    },
                )))
            } else {
                match &self.token {
                    Some(token) => Ok(Some((
                        id,
                        Action::Fetch {
                            commit: self.commit.clone(),
                            token: token.clone(),
                        },
                    ))),
                    None => Err("yardd gave no GitHub token to fetch the build with".to_string()),
                }
            }
        };
        let fetching = format!("{}-fetch", self.id);
        let installing = format!("{}-install", self.id);
        let install = |id: String| {
            Ok(Some((
                id,
                Action::Install {
                    commit: self.commit.clone(),
                    review_left_out: self.review_left_out,
                },
            )))
        };
        let falls_back = matches!(
            self.action,
            OrderKind::Previous | OrderKind::PreviousRelease
        );
        if let Some(last) = last {
            let working = last.outcome == "working";
            let refused_as =
                |reason: &str| last.outcome == "refused" && last.reason.as_deref() == Some(reason);
            if last.answers(&self.id) && !working {
                return match falls_back && refused_as(NOT_THE_PREVIOUS) {
                    true => fetch(fetching),
                    false => Ok(None),
                };
            }
            if falls_back && last.answers(&fetching) {
                return match last.outcome == "fetched" || refused_as(ALREADY_STAGED) {
                    true => install(installing),
                    false => Ok(None),
                };
            }
            if falls_back && last.answers(&installing) {
                return match working {
                    true => install(installing),
                    false => Ok(None),
                };
            }
        }
        match self.action {
            OrderKind::Fetch | OrderKind::FetchRelease => fetch(self.id.clone()),
            OrderKind::Install => install(self.id.clone()),
            OrderKind::Previous | OrderKind::PreviousRelease => Ok(Some((
                self.id.clone(),
                Action::Previous {
                    commit,
                    review_left_out: self.review_left_out,
                },
            ))),
        }
    }

    /// Whether `last` is about this order: one of its requests, or a
    /// worker's word that one was never answered.
    pub(crate) fn is_of(&self, last: &Answer) -> bool {
        last.id
            .as_deref()
            .and_then(|id| id.strip_prefix(self.id.as_str()))
            .is_some_and(|rest| matches!(rest, "" | "-fetch" | "-install"))
    }
}

/// The update helper of this host, seen from the user who may ask it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Helper {
    /// [`ROOT`] but in tests.
    pub(crate) dir: PathBuf,
    /// How often its result is read while one is waited for.
    pub(crate) every: Duration,
    /// How long a request may go without an end. Longer than a download, and
    /// than the most a lane host's install takes.
    pub(crate) limit: Duration,
}

impl Default for Helper {
    fn default() -> Helper {
        Helper {
            dir: PathBuf::from(ROOT),
            every: Duration::from_millis(500),
            limit: Duration::from_secs(20 * 60),
        }
    }
}

/// The build the helper keeps from before the installed one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuildBefore {
    pub(crate) commit: String,
    /// Its `yard`, which can check the config before that build is back.
    pub(crate) cli: PathBuf,
}

impl Helper {
    pub(crate) fn result_file(&self) -> PathBuf {
        self.dir.join("result.json")
    }

    fn request_file(&self) -> PathBuf {
        self.dir.join("request/request.json")
    }

    /// The helper's last result. A file that is missing, unreadable, half
    /// written or without one of the fields is an error.
    pub(crate) fn answer(&self) -> Result<Answer, String> {
        read(&self.result_file())
    }

    /// The build before the installed one, as the helper's `state.json` names
    /// it: the only one a `previous` puts back. `None` when it keeps none.
    pub(crate) fn build_before(&self) -> Result<Option<BuildBefore>, String> {
        #[derive(Deserialize)]
        struct State {
            previous: Option<String>,
            slot: Option<u32>,
        }
        let text = fs::read(self.dir.join("state.json")).map_err(|error| error.to_string())?;
        let state: State = serde_json::from_slice(&text).map_err(|error| error.to_string())?;
        let (Some(commit), Some(slot)) = (state.previous, state.slot) else {
            return Ok(None);
        };
        let cli = self.dir.join(format!("saved-{slot}/yard"));
        Ok(Some(BuildBefore { commit, cli }))
    }

    /// Ask the helper for `action` under `id`, and do not wait. The file is
    /// put there whole, by rename, and only its owner can read it.
    pub(crate) fn request(&self, id: &str, action: &Action) -> Result<(), String> {
        let wrong = |error: std::io::Error| {
            format!("the update helper's request could not be written: {error}")
        };
        let text = serde_json::to_vec(&Request { id, action })
            .map_err(|_| "the update helper's request could not be written".to_string())?;
        let file = self.request_file();
        let staged = file.with_file_name(format!(".request-{}", std::process::id()));
        // One left by a process of the same pid that died here.
        let _ = fs::remove_file(&staged);
        let put = || {
            let mut out = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&staged)?;
            out.write_all(&text)?;
            out.sync_all()?;
            fs::rename(&staged, &file)
        };
        put().map_err(|error| {
            let _ = fs::remove_file(&staged);
            wrong(error)
        })
    }

    /// Ask the helper for `action` under `id` and wait for its end. A
    /// request the helper has answered or works on is not made again.
    pub(crate) fn ask(&self, id: &str, action: &Action) -> Result<Answer, String> {
        let before = self.answer().ok();
        if !before.as_ref().is_some_and(|last| last.answers(id)) {
            self.request(id, action)?;
        }
        let started = Instant::now();
        let mut written = started;
        loop {
            if let Ok(now) = self.answer() {
                if now.answers(id) && now.outcome != "working" {
                    return Ok(now);
                }
                // A request the helper could not read is refused by no id.
                if now.id.is_none() && now.outcome == "refused" && before.as_ref() != Some(&now) {
                    return Err(format!(
                        "the update helper refused the request: {}",
                        now.why()
                    ));
                }
            }
            if started.elapsed() >= self.limit {
                self.withdraw(id);
                return Err(format!(
                    "the update helper did not finish {id} in {} minutes",
                    self.limit.as_secs() / 60
                ));
            }
            // launchd can miss the notice of a request written while the
            // helper is exiting, so one nobody took is written again.
            if written.elapsed() >= self.every * 20 && self.waits(id) {
                self.request(id, action)?;
                written = Instant::now();
            }
            std::thread::sleep(self.every);
        }
    }

    /// Take back a request nobody took, so its token does not stay there.
    fn withdraw(&self, id: &str) {
        if self.waits(id) {
            let _ = fs::remove_file(self.request_file());
        }
    }

    /// Whether the request `id` is there, taken by nobody.
    fn waits(&self, id: &str) -> bool {
        fs::read(self.request_file())
            .ok()
            .and_then(|text| serde_json::from_slice::<serde_json::Value>(&text).ok())
            .is_some_and(|request| request["id"] == id)
    }
}

/// Read a result file, as [`Helper::answer`] does.
pub(crate) fn read(path: &std::path::Path) -> Result<Answer, String> {
    let text = fs::read(path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&text).map_err(|error| error.to_string())
}

#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;
