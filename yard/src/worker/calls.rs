//! The calls yardd sends a worker: launches, tools, reviews and git writes.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use crate::ports::PortError;
use crate::ports::git::live::LiveGit;
use crate::ports::git::{closed_ref, wip_ref};
use crate::ports::job_runner;
use crate::types::TicketId;
use protocol::{CallError, GitCall, JobDirState, JobEntry, Message, TreeEntry};
use tools::Tools;

use super::*;

mod clones;
mod edit;
mod lifecycle;
pub(super) mod relay;

/// The ticket's Git request context, retained if a write is retried.
#[derive(Clone, Copy)]
struct GitWriteContext<'a> {
    base_branch: &'a str,
    reopens: u64,
}

impl Worker {
    /// Forward one of yardd's calls to the runner and send its reply back
    /// on the connection that carried it. A `launch` goes with what is left
    /// of its `start_within_secs`, rounded down, so the runner's count never
    /// runs past the one yardd's order set.
    pub(super) fn call(&self, number: u64, link: &Link, message: Message, arrived: Instant) {
        let message = match message {
            Message::RoleCall { id, route, call } => {
                self.role_call(number, id, *route, *call);
                return;
            }
            Message::OpenRoleRelay { id, route } => {
                self.open_role_relay(number, id, *route);
                return;
            }
            Message::Launch {
                id,
                key,
                mut order,
                token,
            } => {
                if let Some(within) = order.start_within_secs.as_mut() {
                    let spent = arrived.elapsed().as_secs_f64().ceil() as u64;
                    *within = within.saturating_sub(spent);
                }
                self.set_build_threads(&mut order);
                if let Err(error) = self.review_order(&order) {
                    let error = CallError::from_port(&error);
                    self.answer(number, Message::Error { id, error });
                    return;
                }
                if self.config.review {
                    return self.launch_review(number, link, id, key, *order, token);
                }
                self.launch(link, id, key, *order, token)
            }
            Message::Tools {
                sha,
                n,
                repo,
                forbid,
            } => {
                let installed = self.install(link, &repo, &sha, Some(n), &forbid);
                self.gc_tools(link, None);
                match installed {
                    Ok(version) => Message::ToolsOk { n, version },
                    Err(reason) => {
                        eprintln!("yard worker: installing tools {sha} for deploy {n}: {reason}");
                        Message::ToolsFailed { n, sha, reason }
                    }
                }
            }
            Message::Retool { id, key, to } => {
                let _picking = self
                    .tools_gate
                    .read()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(to) = &to
                    && let Err(reason) = self.ensure(link, to)
                {
                    let error = failed(format!("retool {key}: {reason}"));
                    Message::Error {
                        id,
                        error: CallError::from_port(&error),
                    }
                } else {
                    self.forward(link, Message::Retool { id, key, to })
                }
            }
            Message::Update { id, order } => self.update_call(id, &order),
            Message::CloneRepo { id, repo, .. } => self.clone_order(link, id, repo),
            call @ Message::RemoveClone { .. } => self.clones_changed(link, call),
            Message::JobGit {
                id,
                job,
                base_branch,
                call,
                token,
            } => match self.edit_git(link, job, &base_branch, call, token) {
                Ok(ok) => Message::Reply { id, ok },
                Err(error) => Message::Error {
                    id,
                    error: CallError::from_port(&error),
                },
            },
            Message::Git {
                id,
                ticket,
                base_branch,
                reopens,
                call,
                token,
            } if call.writes() => {
                let written = self.write(link, ticket, &base_branch, reopens, call, token);
                match written {
                    Ok(ok) => Message::Reply { id, ok },
                    Err(error) => Message::Error {
                        id,
                        error: CallError::from_port(&error),
                    },
                }
            }
            call @ Message::Git {
                call:
                    GitCall::WorktreeOn { .. }
                    | GitCall::Locate {
                        branch: Some(_), ..
                    },
                ..
            } => {
                let imported = match &call {
                    Message::Git {
                        ticket,
                        call:
                            GitCall::WorktreeOn { branch, .. }
                            | GitCall::Locate {
                                branch: Some(branch),
                                ..
                            },
                        ..
                    } if *branch != format!("yard/{ticket}") => Some((*ticket, branch.clone())),
                    _ => None,
                };
                let reply = self.forward(link, call);
                // yardd's word on which remote branch the ticket took, kept
                // where a lane cannot write: a push goes only there.
                if let (Some((ticket, branch)), Message::Reply { .. }) = (imported, &reply)
                    && let Err(error) = self.record_imported(ticket, &branch)
                {
                    return self.answer(
                        number,
                        Message::Error {
                            id: reply.id().unwrap_or_default(),
                            error: CallError::from_port(&error),
                        },
                    );
                }
                reply
            }
            call @ (Message::ScrubHandoff { .. }
            | Message::RecoverDenial { .. }
            | Message::Events { .. }
            | Message::Find { .. }
            | Message::ToolsOf { .. }
            | Message::Result { .. }
            | Message::Tokens { .. }
            | Message::Session { .. }
            | Message::HubAnswers { .. }
            | Message::StopSession { .. }
            | Message::Fetch { .. }
            | Message::Cancel { .. }
            | Message::Test { .. }
            | Message::Cache { .. }
            | Message::Git { .. }) => self.forward(link, call),
            Message::HeartbeatAck { .. } | Message::Capacity { .. } => return,
            other => {
                eprintln!("yard worker: unexpected message: {other:?}");
                return;
            }
        };
        self.answer(number, message);
    }

    /// Give the running job `key` the message `text` through its
    /// supervisor's send socket, as this worker's own user: `sent`, `held`
    /// or `ended`. The message is written to the supervisor in the order of
    /// its `ticket`, and the answer is waited for after the next message may
    /// follow.
    pub(super) fn send_to_job(
        &self,
        key: &str,
        text: &str,
        ticket: u64,
    ) -> Result<harness::Sent, PortError> {
        self.sends.wait(key, ticket);
        let posted = crate::ports::job_runner::live::check_key(key).and_then(|()| {
            crate::ports::job_runner::builtin::post(&self.config.send_dir().join(key), text)
                .map_err(|error| failed(format!("send to {key}: {error}")))
        });
        self.sends.done(key);
        posted?
            .answer()
            .map_err(|error| failed(format!("send to {key}: {error}")))
    }

    pub(super) fn send_message(&self, number: u64, id: u64, key: &str, text: &str, ticket: u64) {
        let reply = match self.send_to_job(key, text, ticket) {
            Ok(sent) => Message::Reply {
                id,
                ok: serde_json::Value::from(match sent {
                    harness::Sent::Sent => "sent",
                    harness::Sent::Held => "held",
                    harness::Sent::Ended => "ended",
                }),
            },
            Err(error) => Message::Error {
                id,
                error: CallError::from_port(&error),
            },
        };
        self.answer(number, reply);
    }

    /// A reply goes back on the connection that carried the call.
    pub(super) fn answer(&self, number: u64, message: Message) {
        let mut held = self.lock_writer();
        if let Some((n, writer)) = held.as_mut()
            && *n == number
        {
            let _ = writer.write_all(message.line().as_bytes());
        }
    }

    /// Forward a `launch`. One the runner refuses because the version the
    /// job must run with is gone gets that version installed again and is
    /// sent once more; when it cannot be, the error names the version.
    pub(super) fn launch(
        &self,
        link: &Link,
        id: u64,
        key: String,
        order: crate::ports::job_runner::live::Order,
        token: Option<String>,
    ) -> Message {
        let call = || Message::Launch {
            id,
            key: key.clone(),
            order: Box::new(order.clone()),
            token: token.clone(),
        };
        let _picking = self
            .tools_gate
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let reply = self.forward(link, call());
        let gone = match &reply {
            Message::Error { error, .. } => error
                .message
                .split_once(runner::TOOLS_GONE)
                .map(|(_, version)| version.trim().to_string()),
            _ => None,
        };
        let Some(version) = gone else {
            return reply;
        };
        match self.ensure(link, &version) {
            Ok(()) => self.forward(link, call()),
            Err(reason) => {
                let error = failed(format!(
                    "launch {key}: tools version {version} is gone and {TOOLS_GONE_AGAIN}: {reason}"
                ));
                Message::Error {
                    id,
                    error: CallError::from_port(&error),
                }
            }
        }
    }

    /// Make sure `version` is installed: install it again from the tools
    /// repo the last deploy named. A version named with a `delegate` hash,
    /// from before `delegate` left yard, cannot be made again.
    pub(super) fn ensure(&self, link: &Link, version: &str) -> Result<(), String> {
        let root = self
            .config
            .tools
            .as_ref()
            .ok_or("this host keeps no tools")?;
        let tools = Tools::new(root);
        if tools.has(version) {
            return Ok(());
        }
        if !tools::valid_name(version) {
            return Err(format!("{version:?} is not a tools version"));
        }
        let (repo, forbid) = tools.repo().ok_or("no tools repo recorded on this host")?;
        let sha = tools::version_sha(version);
        let made = self.install(link, &repo, sha, None, &forbid)?;
        if made != version {
            return Err(format!(
                "{repo} at {sha} is now version {made}: a version named with a delegate hash cannot be made again"
            ));
        }
        Ok(())
    }

    /// Install the tools repo `repo` at `sha`, as deploy `n` when there is
    /// one. On a split host the runner reads its clone and sends the tree;
    /// on a one-user host the worker reads the clone itself.
    pub(super) fn install(
        &self,
        link: &Link,
        repo: &str,
        sha: &str,
        n: Option<u64>,
        forbid: &[String],
    ) -> Result<String, String> {
        let root = self
            .config
            .tools
            .as_ref()
            .ok_or("this host keeps no tools: worker.toml sets no `tools`")?;
        let tree: Vec<TreeEntry> = match self.split(link) {
            Some(_) => {
                // A GitHub token for the runner's one fetch, got here from
                // `yardd` with the worker's own: the runner holds none, the
                // worker's own never leaves this process, and `yardd`'s
                // `tools` carries none.
                let call = Message::ToolsTree {
                    id: 0,
                    repo: repo.to_string(),
                    sha: sha.to_string(),
                    github_token: Some(crate::ports::job_runner::LaneToken(
                        self.github_token(repo)?,
                    )),
                };
                let value = link.value(call).map_err(|e| e.to_string())?;
                serde_json::from_value(value).map_err(|e| format!("the runner's tree: {e}"))?
            }
            None => tools::tree_of(
                &self.config.host_git(Some(&self.token())),
                &self.config.clones,
                repo,
                sha,
            )?,
        };
        Tools::new(root).install(repo, sha, n, &tree, forbid)
    }

    /// A 1-hour GitHub token for `repo` from `yardd`, limited to reading
    /// the repo's contents (`yard gh-token --read-only`): what a lane's own
    /// git call gets, and all a fetch needs. The worker's own token is in
    /// this one process's environment; the worker's own GitHub set, which
    /// writes, is never asked for, since the token goes to the runner where
    /// jobs run.
    pub(super) fn github_token(&self, repo: &str) -> Result<String, String> {
        // A worker with a `url` or a `socket` asks that address itself, in
        // this process: no child inherits an address from the environment
        // (t-905). Only a worker with neither, on `yardd`'s host, runs
        // `yard gh-token`, which reaches `yardd` by the config its own
        // environment names.
        if self.config.url.is_some() || self.config.socket.is_some() {
            let command = crate::cli::Command::GhToken(crate::cli::GhTokenArgs {
                repo: repo.to_string(),
                workflows: false,
                read_only: true,
                job: None,
            });
            let token = super::link::ask_yardd(&self.config, &self.token(), command)
                .map_err(|error| format!("yardd gave no GitHub token for {repo}: {error}"))?;
            return match token.is_empty() {
                true => Err(format!("yardd gave no GitHub token for {repo}")),
                false => Ok(token),
            };
        }
        let output = self
            .github_token_command(repo)
            .output()
            .map_err(|e| format!("{}: {e}", self.config.yard.display()))?;
        let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
        match (output.status.success(), token.is_empty()) {
            (true, false) => Ok(token),
            _ => Err(format!(
                "yardd gave no GitHub token for {repo}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )),
        }
    }

    /// The `yard gh-token` [`Worker::github_token`] runs, not yet run.
    pub(super) fn github_token_command(&self, repo: &str) -> std::process::Command {
        use std::process::{Command, Stdio};
        let mut command = Command::new(&self.config.yard);
        command
            .args(["gh-token", "--read-only", "--repo", repo])
            .env("YARD_TOKEN", self.token())
            .env_remove("YARD_GIT_TOKEN")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // With no `url` the worker is on `yardd`'s host and reaches it by
        // the config its own environment names, never by a `YARD_URL` it
        // inherited: a lane's names the live `yardd` (t-905).
        match &self.config.url {
            Some(url) => command.env("YARD_URL", url).env_remove("YARD_CONFIG"),
            None => command.env_remove("YARD_URL"),
        };
        // A test's environment is the lane's it runs in, whose
        // `YARD_CONFIG` names the live `yardd` too: a test worker reaches
        // only the `url` it was given (t-905).
        #[cfg(test)]
        if self.config.url.is_none() {
            command.env_remove("YARD_CONFIG");
        }
        command
    }

    /// Remove each version no pending or running job names, keeping
    /// `current` and the newest few, and install again each version such a
    /// job names that is gone. `ended` is a job that just ended, which no
    /// longer counts whatever its dir says yet. Holds [`Worker::tools_gate`]
    /// throughout. Skipped when the runner cannot say which jobs are which.
    pub(super) fn gc_tools(&self, link: &Link, ended: Option<&str>) {
        let Some(root) = &self.config.tools else {
            return;
        };
        let _alone = self
            .tools_gate
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let jobs = match self.jobs(link) {
            Ok(jobs) => jobs,
            Err(error) => {
                eprintln!("yard worker: tools GC skipped, listing the runner's jobs: {error}");
                return;
            }
        };
        let counting: Vec<&JobEntry> = jobs
            .iter()
            // A lost job's session may still run until its wait stops it.
            .filter(|job| {
                matches!(
                    job.state,
                    JobDirState::Pending | JobDirState::Running | JobDirState::Lost
                )
            })
            .filter(|job| Some(job.key.as_str()) != ended)
            .collect();
        let in_use: std::collections::HashSet<String> = counting
            .iter()
            .filter_map(|job| job.tools.clone())
            .collect();
        let running: Vec<String> = counting.iter().map(|job| job.key.clone()).collect();
        let running_on: std::collections::HashMap<&str, &str> = counting
            .iter()
            .filter_map(|job| Some((job.key.as_str(), job.tools.as_deref()?)))
            .collect();
        let tools = Tools::new(root);
        // A version a job runs that is gone and cannot be made again: each
        // job on it is failed, with the version named, rather than left
        // running on a dangling link.
        for version in &in_use {
            if tools.has(version) {
                continue;
            }
            let Err(reason) = self.ensure(link, version) else {
                continue;
            };
            let note = format!("tools version {version} is gone and {TOOLS_GONE_AGAIN}: {reason}");
            eprintln!("yard worker: {note}");
            for key in &running {
                if running_on.get(key.as_str()) != Some(&version.as_str()) {
                    continue;
                }
                let failed = link.value(Message::Fail {
                    id: 0,
                    key: key.clone(),
                    note: note.clone(),
                });
                if let Err(error) = failed {
                    eprintln!("yard worker: failing {key}, which runs tools {version}: {error}");
                }
            }
        }
        for version in tools.gc(&in_use) {
            eprintln!("yard worker: removed tools version {version}, which no job runs");
        }
    }

    /// Whether `order` is one this worker takes: the review worker takes
    /// only an order with a head to fetch, and a lane host's worker none.
    pub(super) fn review_order(&self, order: &job_runner::live::Order) -> Result<(), PortError> {
        match (self.config.review, order.review.is_some()) {
            (false, false) | (true, true) => Ok(()),
            (true, false) => Err(failed(
                "the review worker takes only an order with a head to fetch".to_string(),
            )),
            (false, true) => Err(failed(
                "a lane host's worker takes no review order".to_string(),
            )),
        }
    }

    /// The review worker's launch (identities.md, the amendment of
    /// 2026-12-06). The runner first keeps the order, with no fetch token,
    /// and the worker answers `started` with the order's nonce and head, from
    /// which `yardd` writes the job's receipt. Only then does the worker ask
    /// `yardd` for the fetch token, naming the job, and send the launch again
    /// with it, which fetches the head and starts the job. A token refused,
    /// or a launch that fails after `started` went out, ends the job: it is
    /// stopped under its key, so it ends failed and the pass takes the
    /// normal retry.
    pub(super) fn launch_review(
        &self,
        number: u64,
        link: &Link,
        id: u64,
        key: String,
        order: job_runner::live::Order,
        token: Option<String>,
    ) {
        let mut kept = order.clone();
        if let Some(review) = kept.review.as_mut() {
            review.fetch_token = None;
        }
        let reply = self.launch(link, id, key.clone(), kept, token.clone());
        let started = matches!(reply, Message::Started { .. });
        self.answer(number, reply);
        if !started {
            return;
        }
        // A job that runs already (a launch sent again) needs no second one.
        let found = link.value(Message::Find {
            id: 0,
            key: key.clone(),
        });
        if found.is_ok_and(|found| !found.is_null()) {
            return;
        }
        let Some(repo) = order.review.as_ref().map(|review| review.repo.clone()) else {
            return;
        };
        let issued = fetch_token_from(&self.config, &self.token(), &repo, &key);
        let launched = issued.and_then(|issued| {
            let mut order = order;
            if let Some(review) = order.review.as_mut() {
                review.fetch_token = Some(job_runner::LaneToken(issued));
            }
            match self.launch(link, id, key.clone(), order, token) {
                Message::Started { .. } => Ok(()),
                Message::Error { error, .. } => Err(failed(error.message)),
                other => Err(failed(format!("unexpected reply to launch: {other:?}"))),
            }
        });
        if let Err(error) = launched {
            eprintln!("yard worker: launching {key} after its start was answered: {error}");
            if let Err(error) = stop_named(link, &key) {
                eprintln!("yard worker: stopping {key}, which could not launch: {error}");
            }
        }
    }

    /// Where the branch yardd imported `ticket` on is kept: the worker's own
    /// root, which no lane can write.
    pub(super) fn imported_file(&self, ticket: TicketId) -> PathBuf {
        self.config
            .bare()
            .join(".imported")
            .join(ticket.to_string())
    }

    pub(super) fn record_imported(&self, ticket: TicketId, branch: &str) -> Result<(), PortError> {
        let file = self.imported_file(ticket);
        // Written whole under another name and renamed over the file, so a
        // crash leaves the old value or the new one, never a prefix of it.
        let temp = file.with_extension("tmp");
        let written = file
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&temp, branch))
            .and_then(|()| fs::rename(&temp, &file));
        written.map_err(|e| PortError::Failed {
            port: "git",
            message: format!("{}: {e}", file.display()),
        })
    }

    /// The branch yardd imported `ticket` on, if it did.
    pub(super) fn imported(&self, ticket: TicketId) -> Option<String> {
        let text = fs::read_to_string(self.imported_file(ticket)).ok()?;
        Some(text.trim().to_string()).filter(|branch| !branch.is_empty())
    }

    /// A `git` call that writes to the remote: a push, a save or a delete.
    /// The runner, with the lane's token, writes the commit to send as a
    /// bundle; this process fetches it into its own bare repository and
    /// pushes from there with its own token, so no git that holds a token
    /// that can write runs where a lane can write (identities.md, ticket 16).
    /// A delete needs nothing of the lane's.
    ///
    /// A push waits for a rotate under way and takes the token it left; one
    /// that fails while a rotate replaced the token under it is run once
    /// more with the new one.
    pub(super) fn write(
        &self,
        link: &Link,
        ticket: TicketId,
        base_branch: &str,
        reopens: u64,
        call: GitCall,
        token: Option<String>,
    ) -> Result<serde_json::Value, PortError> {
        let context = GitWriteContext {
            base_branch,
            reopens,
        };
        let first = {
            let _holding = self.gate.hold();
            let held = self.token();
            let rebound = self.rebound(link);
            let written = self.write_as(
                rebound.as_deref().unwrap_or(link),
                ticket,
                context,
                call.clone(),
                token.clone(),
                &held,
            );
            (written, held)
        };
        match first {
            (Err(_), used) if used != self.token() => {
                let _holding = self.gate.hold();
                let now = self.token();
                let rebound = self.rebound(link);
                let link = rebound.as_deref().unwrap_or(link);
                self.write_as(link, ticket, context, call, token, &now)
            }
            (written, _) => written,
        }
    }

    /// The link a push uses in place of its own: when a rotate hung its
    /// connection up while it waited for the token, the link of the
    /// connection that registered with the new token, so it lands with that
    /// token. `None` while its own link is alive.
    pub(super) fn rebound(&self, own: &Link) -> Option<Arc<Link>> {
        if own.is_alive() {
            return None;
        }
        self.current_link
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|current| current.is_alive())
    }

    /// [`Worker::write`], pushing with the worker's token `worker_token`.
    fn write_as(
        &self,
        link: &Link,
        ticket: TicketId,
        context: GitWriteContext<'_>,
        call: GitCall,
        token: Option<String>,
        worker_token: &str,
    ) -> Result<serde_json::Value, PortError> {
        let GitWriteContext {
            base_branch,
            reopens,
        } = context;
        use crate::ports::git::live::bundle::{Bundled, Outgoing, PushTo, repo_of};
        let git_failed = |message: String| PortError::Failed {
            port: "git",
            message,
        };
        let json = |value: Result<serde_json::Value, serde_json::Error>| {
            value.map_err(|e| git_failed(e.to_string()))
        };
        let own = format!("yard/{ticket}");
        let bundle = |repo: &str, outgoing: Outgoing| -> Result<Option<Bundled>, PortError> {
            let call = GitCall::Bundle {
                repo: repo.to_string(),
                outgoing,
                whole: false,
                entire: false,
                kept: false,
            };
            let message = Message::Git {
                id: 0,
                ticket,
                base_branch: base_branch.to_string(),
                reopens,
                call,
                token: token.clone(),
            };
            match link.call(message)? {
                Message::Reply { ok, .. } => serde_json::from_value(ok)
                    .map_err(|e| git_failed(format!("the runner's bundle: {e}"))),
                Message::Error { error, .. } => Err(error.into_port("git")),
                other => Err(git_failed(format!(
                    "unexpected reply from the runner: {other:?}"
                ))),
            }
        };
        let worktree_repo = |worktree: &crate::ports::git::Worktree| {
            if worktree.branch != own {
                return Err(git_failed(format!(
                    "worktree {} is on {}, not {ticket}'s branch",
                    worktree.path.display(),
                    worktree.branch
                )));
            }
            repo_of(&self.config.worktrees, worktree, ticket)
        };
        let mut bare = LiveGit::new(self.config.bare(), self.config.bare());
        bare.main = base_branch.to_string();
        bare.credential_config = LiveGit::credential_config_from_env();
        bare.yard = Some(self.config.yard.clone());
        bare.url = self.config.url.clone();
        bare.token = Some(worker_token.to_string());
        // Everything the runner's bundle call and the push need checking runs
        // once the repository's lock is held (`push_bundled`): a push that
        // waited behind another ticket's finds, after the wait, its
        // connection gone or its ticket closed, and goes nowhere.
        let pushed =
            |repo: &str, outgoing: Outgoing, to: &dyn Fn(&Bundled) -> Result<PushTo, PortError>| {
                bare.push_bundled(repo, ticket, || {
                    if !link.is_alive() {
                        return Err(git_failed(format!(
                            "git for {ticket}: the connection that sent it has dropped"
                        )));
                    }
                    let Some(bundled) = bundle(repo, outgoing)? else {
                        return Ok(None);
                    };
                    let to = to(&bundled)?;
                    Ok(Some((bundled, to)))
                })
            };
        // A lane writes its worktree's config, so where its branch tracks is
        // checked against what yardd said: the branch it imported the ticket
        // on, or the ticket's own.
        let branch_to = |bundled: &Bundled| -> Result<PushTo, PortError> {
            match (self.imported(ticket), bundled.target.as_deref()) {
                (Some(imported), _) => Ok(PushTo::Imported(imported)),
                (None, None) => Ok(PushTo::Branch(own.clone())),
                (None, Some(target)) if target == own => Ok(PushTo::Branch(own.clone())),
                (None, Some(target)) => Err(git_failed(format!(
                    "{ticket}'s branch tracks {target}, which yardd never imported it on: \
                     refusing to push there"
                ))),
            }
        };
        let forced = |reference: String| move |_: &Bundled| Ok(PushTo::Forced(reference.clone()));
        let missing = || git_failed(format!("{ticket} has no worktree to push"));
        // As the runner does for its calls: nothing a dropped connection
        // carried starts.
        if !link.is_alive() {
            return Err(git_failed(format!(
                "git for {ticket}: the connection that sent it has dropped"
            )));
        }
        #[cfg(test)]
        self.pushed_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(worker_token.to_string());
        match call {
            GitCall::Push { worktree, .. } => {
                let repo = worktree_repo(&worktree)?;
                let pushed = pushed(&repo, Outgoing::Head, &branch_to)?;
                json(serde_json::to_value(pushed.ok_or_else(missing)?))
            }
            GitCall::SaveWip { worktree } => {
                let repo = worktree_repo(&worktree)?;
                let to = forced(wip_ref(&own));
                let saved = pushed(&repo, Outgoing::Wip, &to)?;
                json(serde_json::to_value(saved.ok_or_else(missing)?))
            }
            GitCall::SaveClosed { repo } => {
                let to = forced(closed_ref(ticket));
                json(serde_json::to_value(pushed(&repo, Outgoing::Closed, &to)?))
            }
            GitCall::DeleteBranch { repo, imported } => {
                // The runner first records the close, under the ticket's
                // lock, so no late call from a dead pass brings the branch
                // or its worktree back. Only a close deletes the branch.
                let close = Message::Git {
                    id: 0,
                    ticket,
                    base_branch: base_branch.to_string(),
                    reopens,
                    call: GitCall::DeleteBranch {
                        repo: repo.clone(),
                        imported: imported.clone(),
                    },
                    token: None,
                };
                match link.call(close)? {
                    Message::Reply { .. } => {}
                    Message::Error { error, .. } => return Err(error.into_port("git")),
                    other => {
                        return Err(git_failed(format!(
                            "unexpected reply from the runner: {other:?}"
                        )));
                    }
                }
                json(serde_json::to_value(bare.delete_bare_branch(
                    &repo,
                    ticket,
                    imported.as_deref(),
                )?))
            }
            GitCall::DeleteClosed { repo } => json(serde_json::to_value(
                bare.delete_bare_closed(&repo, ticket)?,
            )),
            other => Err(git_failed(format!("not a write: {other:?}"))),
        }
    }

    /// The runner's reply to `call`, or an `error` saying why there is none.
    pub(super) fn forward(&self, link: &Link, call: Message) -> Message {
        let id = call.id().unwrap_or_default();
        link.call(call).unwrap_or_else(|error| Message::Error {
            id,
            error: CallError::from_port(&error),
        })
    }
}
