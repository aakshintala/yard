//! The runner's tools versions (worker.md section 9): which version a job
//! runs with, what its link names, `tools_of`, `retool` and the tools tree a
//! worker asks for.

use std::fs;
use std::path::Path;

use super::{Answer, NO_SKILLS_TABLE, Runner};
use crate::ports::PortError;
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::live::{ORDER, Order, OrderTools, TOOLS_LINK, check_key};
use crate::worker::protocol::JobTools;
use crate::worker::tools::{self, Tools};
use crate::worker::{failed, key_ticket};

/// What a launch's error starts its reason with when the tools version the
/// job must run with is not on the host: the worker installs it again and
/// retries, or fails naming it.
pub(crate) const TOOLS_GONE: &str = "tools version gone: ";

impl Runner {
    /// The tools a job under `key` runs with, whose version must be on the
    /// host: a job dir that exists keeps the version its link names; a new
    /// resume takes the version of the job it resumes; any other new job the
    /// version `current` names. None when `yardd` has no `[tools]` (the
    /// order's `pin_tools`), when the host keeps no tools or holds no version
    /// yet, or for the resume of an unpinned job. A version that is not on
    /// the host fails with [`TOOLS_GONE`], so the worker installs it again or
    /// the job fails naming it.
    pub(super) fn pick_tools(
        &self,
        key: &str,
        order: &Order,
    ) -> Result<Option<OrderTools>, PortError> {
        let dir = self.config.state.join(key);
        let Some(root) = self.config.tools.as_ref().filter(|_| order.pin_tools) else {
            return Ok(None);
        };
        let tools = Tools::new(root);
        let version = if dir.exists() {
            link_version(&dir)
        } else {
            match order.resume.as_deref() {
                Some(from) => link_version(&self.config.state.join(from)),
                // A host set to pin that has no `current` (it was removed
                // after the worker registered holding one) waits for a
                // deploy: a job started here would run unpinned.
                None => Some(tools.current().map(|at| at.version).ok_or_else(|| {
                    PortError::NoTools {
                        host: self.config.host.clone(),
                    }
                })?),
            }
        };
        if let Some(version) = &version
            && !tools.has(version)
        {
            return Err(failed(format!("launch {key}: {TOOLS_GONE}{version}")));
        }
        Ok(version.map(|version| OrderTools {
            dir: tools.dir(&version),
            skills: self
                .config
                .skills
                .values()
                .filter(|name| !name.is_empty())
                .cloned()
                .collect(),
        }))
    }

    /// The tools the job under `key` runs with, as its link names them.
    pub(crate) fn job_tools(&self, key: &str) -> Option<JobTools> {
        let dir = self.config.state.join(key);
        let version = link_version(&dir)?;
        let mut unpinned: Vec<String> = self
            .config
            .skills
            .iter()
            .filter(|(_, name)| name.is_empty())
            .map(|(harness, _)| harness.clone())
            .collect();
        // The harness the job's order names, when it names one: one the
        // table does not list, or lists with no variable, reads its live
        // skills dir.
        let named = fs::read_to_string(dir.join(ORDER))
            .ok()
            .and_then(|text| serde_json::from_str::<Order>(&text).ok())
            .and_then(|order| order.harness)
            .map(|harness| harness.name);
        if let Some(name) = named
            && !self.config.skills.is_empty()
            && !self.config.skills.contains_key(&name)
            && !unpinned.contains(&name)
        {
            unpinned.push(name);
        }
        // A host with no `[skills]` maps no harness's skills dir, so a model
        // job there reads its harness's live one: said, not left silent. A
        // check has no harness.
        let model_job = fs::read_to_string(dir.join("kind"))
            .is_ok_and(|kind| !kind.trim().is_empty() && kind.trim() != JobKind::Check.to_string());
        if model_job && self.config.skills.is_empty() {
            unpinned.push(NO_SKILLS_TABLE.to_string());
        }
        Some(JobTools { version, unpinned })
    }

    /// The tree of the tools repo `repo` at `sha`, read from this runner's
    /// clone, for a worker that cannot read the clone itself.
    pub(crate) fn tools_tree(
        &self,
        repo: &str,
        sha: &str,
        github_token: Option<crate::ports::job_runner::LaneToken>,
    ) -> Result<Answer, PortError> {
        let parts: Vec<&str> = repo.split('/').collect();
        let named = parts.len() == 2 && parts.iter().all(|p| tools::valid_name(p) && *p != "..");
        if !named || !sha.chars().all(|c| c.is_ascii_hexdigit()) || sha.is_empty() {
            return Err(failed(format!(
                "tools tree: {repo}@{sha} is not a repo and commit"
            )));
        }
        // The one token of the call, for the fetch alone: the runner holds
        // no `yard` token of the worker's.
        let mut git = self.config.host_git(None);
        git.github_token = github_token.map(|token| token.0);
        let tree = tools::tree_of(&git, &self.config.clones, repo, sha).map_err(failed)?;
        serde_json::to_value(tree)
            .map(Answer::Value)
            .map_err(|e| failed(e.to_string()))
    }

    /// `tools_of`: the tools the job under `key` runs with, read under the
    /// ticket's lock. A `retool` moves the link under that lock, so this
    /// read comes before a move still queued on it, which then finds its
    /// connection dropped and refuses, or after the move.
    pub(crate) fn tools_of(&self, key: &str) -> Result<Answer, PortError> {
        check_key(key)?;
        let ticket = key_ticket(key).ok_or_else(|| failed(format!("key {key} names no ticket")))?;
        let tools = self.locked(ticket, || self.job_tools(key))?;
        serde_json::to_value(tools)
            .map(Answer::Value)
            .map_err(|e| failed(e.to_string()))
    }

    /// Under the ticket's lock, unless by then the connection that carried
    /// it has dropped, point the job under `key` at the installed version
    /// `to`: its link is replaced in one rename, so the job finds one
    /// version or the other at every moment. Answers `{from, to}`.
    ///
    /// A retool whose connection dropped is one whose `yardd` may already
    /// have read the link with `tools_of` on a new connection and settled
    /// the written move as not made; moving the link after that would leave
    /// the job's record naming a version it does not run.
    pub(crate) fn retool_if(
        &self,
        key: &str,
        to: Option<&str>,
        open: impl FnOnce() -> bool,
    ) -> Result<Answer, PortError> {
        check_key(key)?;
        let ticket = key_ticket(key).ok_or_else(|| failed(format!("key {key} names no ticket")))?;
        let root = self
            .config
            .tools
            .as_ref()
            .ok_or_else(|| failed("this host keeps no tools versions".to_string()))?;
        let tools = Tools::new(root);
        let to = match to {
            Some(to) => to.to_string(),
            None => tools
                .current()
                .map(|at| at.version)
                .ok_or_else(|| failed("this host has no current tools version".to_string()))?,
        };
        if !tools.has(&to) {
            return Err(failed(format!("tools version {to} is not installed")));
        }
        let dir = self.config.state.join(key);
        let from = self.locked(ticket, || {
            if !open() {
                return Err(failed(format!(
                    "retool {key}: the connection that sent it has dropped"
                )));
            }
            let from = link_version(&dir)
                .ok_or_else(|| failed(format!("job {key} is not pinned to a tools version")))?;
            tools::replace_link(&tools.dir(&to), &dir.join(TOOLS_LINK))
                .map_err(|e| failed(format!("retool {key}: {e}")))?;
            Ok::<_, PortError>(from)
        })??;
        Ok(Answer::Value(serde_json::json!({"from": from, "to": to})))
    }
}

/// The tools version the job dir `dir`'s link names.
pub(crate) fn link_version(dir: &Path) -> Option<String> {
    let target = fs::read_link(dir.join(TOOLS_LINK)).ok()?;
    Some(target.file_name()?.to_str()?.to_string())
}
