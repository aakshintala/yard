//! The `yard/ci` verdict on an open PR no ticket owns
//! (`docs/design/ci-throughput.md`, section 1, "Which PRs get `yard/ci`"): a
//! docs PR, a workflow PR pushed by hand, a coordinator's PR. Decided as a
//! ticket's PR is (`drive/ci_verdict.rs`) and posted once its head's runs
//! end.
//!
//! Holds: `hand_verdicts`, one pass over a repo's open PRs against its base
//! branch: a fork's PR is skipped unread, a ticket's PR is left to its
//! ticket's pass, and every other gets the verdict on its head when it
//! changes.
//!
//! Edit it for: Which PRs no ticket owns get `yard/ci`, and when it is
//! posted on them.

use super::drive::{Decider, Posted};
use super::settings::Settings;
use super::verdict::CI_CONTEXT;
use crate::conductor::ConductorError;
use crate::ports::github::{GitHub, OpenPull};
use crate::store::Store;
use crate::types::{CommitSha, PrNumber};

/// A `yard/ci` status [`hand_verdicts`] posted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandVerdict {
    pub(crate) pr: PrNumber,
    pub(crate) head: CommitSha,
    pub(crate) state: String,
    pub description: String,
}

/// Post `yard/ci` on each open PR against `repo`'s base branch whose head
/// branch is in the repo and no open ticket's, when `repo` sets
/// `ci_verdict`. A verdict is posted when the head's runs have all ended and
/// it differs from the last one posted there; while a run goes on nothing is
/// posted, so a PR whose CI never ran gets no status. A PR whose verdict
/// cannot be decided is named on stderr and the others go on. What was
/// posted, in PR order.
pub fn hand_verdicts(
    store: &Store,
    github: &dyn GitHub,
    settings: &Settings<'_>,
    repo: &str,
) -> Result<Vec<HandVerdict>, ConductorError> {
    let (Some(gate), Some(base)) = (settings.ci_verdict(), settings.base_branch()) else {
        return Ok(Vec::new());
    };
    let mut pulls = github.open_prs(repo, base)?;
    pulls.sort_by_key(|pull| pull.number);
    let open: Vec<PrNumber> = pulls.iter().map(|pull| pull.number).collect();
    store.forget_hand_verdicts(repo, &open)?;
    let decider = Decider {
        store,
        code_host: github,
        repo,
        flake: settings.flake(),
    };
    let mut posted = Vec::new();
    for pull in &pulls {
        // A fork's PR is triaged first and merged by hand if wanted: none
        // of its artifacts is read.
        if pull.fork || store.ticket_branch(repo, &pull.branch)? {
            continue;
        }
        match one(store, github, &decider, &gate, repo, pull) {
            Ok(Some(verdict)) => posted.push(verdict),
            Ok(None) => {}
            Err(error) => eprintln!("yardd: {CI_CONTEXT} on {repo} PR #{}: {error}", pull.number),
        }
    }
    Ok(posted)
}

/// The verdict on `pull`'s head, posted when it is decided and new.
fn one(
    store: &Store,
    github: &dyn GitHub,
    decider: &Decider<'_>,
    gate: &crate::config::CiVerdictGate,
    repo: &str,
    pull: &OpenPull,
) -> Result<Option<HandVerdict>, ConductorError> {
    let last = match store.hand_verdict(repo, pull.number)? {
        Some((head, payload)) if head == pull.head.0 => Some(
            serde_json::from_value::<Posted>(payload).map_err(crate::store::StoreError::Json)?,
        ),
        _ => None,
    };
    let (decided, _running) = decider.decide(None, gate, &pull.head, last.as_ref())?;
    // Undecided, nothing is posted: the runs have not ended, or a read
    // failed and the next pass reads again. A verdict posted on the head
    // before a rerun stands until the rerun ends.
    if decided.state == "pending" {
        return Ok(None);
    }
    let same = last.as_ref().is_some_and(|last| {
        last.state == decided.state
            && last.description == decided.description
            && last.runs == decided.runs
    });
    let payload = serde_json::to_value(&decided).map_err(crate::store::StoreError::Json)?;
    if same {
        store.record_hand_verdict(repo, pull.number, &pull.head.0, &payload)?;
        return Ok(None);
    }
    github.post_ci_status(repo, &pull.head, &decided.state, &decided.description)?;
    store.record_hand_verdict(repo, pull.number, &pull.head.0, &payload)?;
    Ok(Some(HandVerdict {
        pr: pull.number,
        head: pull.head.clone(),
        state: decided.state,
        description: decided.description,
    }))
}
