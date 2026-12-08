//! A push that edits a workflow (`docs/design/identities.md`, section 5,
//! D-161-1). The conductor records the head it held back as `push.held`
//! before it parks with `workflow_edit`, and a `permissions:` change also
//! asks the owner, as a question with `keep_list` set. An unpark of that park
//! records the push the role made: yardd reads the remote branch's head with
//! its own token, and when it is the held head appends `push.done` before
//! `unparked`. The unpark is refused while the remote branch is elsewhere,
//! and, for a `permissions:` change, until the owner's approving answer is
//! recorded.

use std::sync::Arc;

use serde_json::{Value, json};

use super::parks::stop_reason;
use super::{EventRow, Held, NewPost, PARK_BUNDLED, PostKind, Store, StoreError, YARDD, open_stop};
use crate::conductor::WorkflowEdits;
use crate::ports::git::live::bundle::Outgoing;
use crate::types::{CommitSha, TicketId};

/// The event the conductor appends before a `workflow_edit` park: `commit`
/// (the head it did not push), `branch` (the remote branch the push goes
/// to), `paths` (the workflow paths the push changes), `permissions` (of
/// those, the ones whose `permissions:` change) and `question` (the owner's
/// question post, null when none).
pub const PUSH_HELD: &str = "push.held";

use super::workflow_question::APPROVE;

/// Reads the head of `branch` of `repo` on the remote, as yardd with its own
/// token: `None` when the branch is not there.
pub type BranchHeads = Arc<dyn Fn(&str, &str) -> Result<Option<CommitSha>, String> + Send + Sync>;

impl Store {
    /// The store with `heads` as the way an unpark of a `workflow_edit` park
    /// reads the remote branch.
    pub fn with_branch_heads(mut self, heads: BranchHeads) -> Store {
        self.branch_heads = Some(heads);
        self
    }

    /// Record, under the claim, that the push of `commit` to `branch` is held
    /// for a role because of `edits`, and return the owner's question when
    /// a `permissions:` path is among them. The question is posted in the
    /// same transaction, once per held head: a pass that holds the same head
    /// again, since the last release, keeps the question it asked.
    pub fn hold_push(
        &self,
        held: Held<'_>,
        commit: &CommitSha,
        branch: &str,
        edits: &WorkflowEdits,
    ) -> Result<Option<i64>, StoreError> {
        self.while_held(held, || {
            let rows = self.events(held.ticket)?;
            let asked = since_release(&rows)
                .iter()
                .rev()
                .find(|row| row.name == PUSH_HELD && row.payload["commit"] == json!(commit))
                .and_then(|row| row.payload["question"].as_i64());
            let question = match (asked, edits.permissions.is_empty()) {
                (Some(asked), _) => Some(asked),
                (None, true) => None,
                (None, false) => Some(self.ask_owner(held.ticket, edits)?),
            };
            let payload = json!({
                "commit": commit,
                "branch": branch,
                "paths": edits.paths,
                "permissions": edits.permissions,
                "question": question,
            });
            self.append_event(held.ticket, PUSH_HELD, &payload)?;
            Ok(question)
        })
    }

    /// Post the owner's question for a `permissions:` change, built from
    /// the two sides of each changed file (console-api.md Amendment 14).
    fn ask_owner(&self, ticket: TicketId, edits: &WorkflowEdits) -> Result<i64, StoreError> {
        let record = self.ticket(ticket)?;
        let body = super::workflow_question::permissions_question(
            &record.title,
            ticket,
            &record.repo,
            &edits.changes,
            self.routing.workflow_diff_max_lines,
        );
        let post = self.new_post(&NewPost {
            sender: YARDD.to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(ticket),
            reply_to: None,
            body: serde_json::to_string(&body)?,
        })?;
        Ok(post.id)
    }

    /// What releasing the ticket's park appends before `unparked`, from its
    /// record `rows`: nothing when the park is not `workflow_edit`; else
    /// `push.done` of the held head, once the remote branch is at it and,
    /// for a `permissions:` change, the owner has approved. Refused, naming
    /// why, otherwise.
    pub(super) fn release_workflow_edit(
        &self,
        ticket: TicketId,
        rows: &[EventRow],
    ) -> Result<Vec<(String, Value)>, String> {
        let open = since_release(rows);
        let park = open.iter().rposition(|row| row.name == "parked");
        let Some(park) = park.filter(|&at| open[at].payload["reason"] == "workflow_edit") else {
            return Ok(Vec::new());
        };
        let Some(held) = open[..park].iter().rev().find(|row| row.name == PUSH_HELD) else {
            return Err(format!(
                "{ticket}'s workflow_edit park records no held push to release"
            ));
        };
        let commit = held.payload["commit"].as_str().unwrap_or_default();
        let branch = held.payload["branch"].as_str().unwrap_or_default();
        if let Some(question) = held.payload["question"].as_i64()
            && !self.owner_approved(question).map_err(|e| e.to_string())?
        {
            return Err(format!(
                "{ticket}'s push changes a workflow's `permissions:`: it waits for the owner's \
                 approving answer to question {question}"
            ));
        }
        let Some(heads) = &self.branch_heads else {
            return Err(format!(
                "{ticket}'s workflow_edit park is released through yardd, which reads the \
                 remote branch"
            ));
        };
        let repo = self.ticket(ticket).map_err(|e| e.to_string())?.repo;
        match heads(&repo, branch)? {
            Some(remote) if remote.0 == commit => {
                // As `Event::Pushed` is recorded: the publish node's result.
                Ok(vec![(
                    "push.done".to_string(),
                    json!({ "commit": commit, "node": "publish", "outcome": "done" }),
                )])
            }
            Some(remote) => Err(format!(
                "{ticket}'s branch {branch} is at {} on the remote, not at the held head {commit}: \
                 push {commit} with the `workflows` token, then unpark",
                remote.0
            )),
            None => Err(format!(
                "{ticket}'s branch {branch} is not on the remote, not at the held head {commit}: \
                 push {commit} with the `workflows` token, then unpark"
            )),
        }
    }

    /// Whether the owner's answer that holds on `question` picks the option
    /// that approves, made where it counts as approval of a keep-list item
    /// (`docs/design/identities.md`, sections 4 and 4a): on the console, or
    /// recorded in a role's session as `owner_session` on the question. A
    /// role's or team's decision, ratified or not, is no owner answer and
    /// never counts.
    fn owner_approved(&self, question: i64) -> Result<bool, StoreError> {
        let approve = format!("{APPROVE}. ");
        let console = self.owner_answers(YARDD)?.iter().any(|answer| {
            answer.post.reply_to == Some(question)
                && answer.approves
                && answer.holds
                && answer.post.body.starts_with(&approve)
        });
        if console {
            return Ok(true);
        }
        for decision in self.select_decisions(
            "WHERE kind = 'owner_session' AND retracted_at IS NULL AND topic = ?1",
            [question],
        )? {
            if decision.text.starts_with(&approve) && self.owner_answer_holds(&decision)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// What `yard park bundle` hands the taker of a `workflow_edit` park
/// (parks.md section 3b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkCommit {
    /// The park's taker.
    pub taker: String,
    /// The open park's own record: a release and a new park is another.
    pub park_seq: i64,
    /// The commit the runner bundles: the worktree's head for a held push,
    /// what a close saves for a held close.
    pub outgoing: Outgoing,
    /// For a held push, the head `push.held` recorded: the bundle must hold
    /// it. `None` for a close, whose commit the runner makes from the
    /// worktree as it stands, as the close's save does.
    pub held: Option<CommitSha>,
    /// The ref the taker pushes the commit to.
    pub reference: String,
}

impl Store {
    /// The commit `yard park bundle` gives `caller` for `ticket`. Refused,
    /// naming why, when the ticket has no open park, its park is not
    /// `workflow_edit`, or `caller` is not the park's taker. `admin` is the
    /// owner over SSH, so it gets the commit of a park the owner takes.
    pub fn park_commit(
        &self,
        ticket: TicketId,
        caller: &str,
        admin: bool,
    ) -> Result<ParkCommit, StoreError> {
        let refuse = |why: String| StoreError::Refused {
            ticket,
            reason: format!("{ticket}'s commit not bundled: {why}"),
        };
        let events = self.events(ticket)?;
        let (Some(stop), Some(root)) = (open_stop(&events), self.open_park(ticket)?) else {
            return Err(refuse("it is not parked".to_string()));
        };
        let park = &events[stop];
        let reason = stop_reason(&park.name, &park.payload).unwrap_or_default();
        if reason != "workflow_edit" {
            return Err(refuse(format!(
                "it is parked {reason}; only a workflow_edit park holds a commit for its taker \
                 to push"
            )));
        }
        let taker = root.addressee;
        if caller != taker && !(admin && taker == "owner") {
            return Err(refuse(format!(
                "the park's taker is {taker}, not {caller}; only the taker gets its commit"
            )));
        }
        // A close's park: the commit is what the close saves.
        if park.payload["step"] == "after_merge" {
            return Ok(ParkCommit {
                taker,
                park_seq: park.seq,
                outgoing: Outgoing::Closed,
                held: None,
                reference: crate::ports::git::closed_ref(ticket),
            });
        }
        let Some(held) = since_release(&events[..stop])
            .iter()
            .rev()
            .find(|row| row.name == PUSH_HELD)
        else {
            return Err(refuse(
                "its workflow_edit park records no held push".to_string(),
            ));
        };
        let commit = held.payload["commit"].as_str().unwrap_or_default();
        let branch = held.payload["branch"].as_str().unwrap_or_default();
        Ok(ParkCommit {
            taker,
            park_seq: park.seq,
            outgoing: Outgoing::Head,
            held: Some(CommitSha(commit.to_string())),
            reference: format!("refs/heads/{branch}"),
        })
    }

    /// Record that `by` got `commit` as a bundle of `ticket`'s
    /// `workflow_edit` park: `park.bundled`. In one transaction it reads
    /// the park again and refuses unless it is the very park `park` was
    /// read from and `by` is still its taker, so a park released, moved or
    /// replaced while the runner built the bundle gives nothing.
    pub fn record_park_bundle(
        &self,
        ticket: TicketId,
        park: &ParkCommit,
        commit: &CommitSha,
        by: &str,
        admin: bool,
    ) -> Result<EventRow, StoreError> {
        let tx = self.join()?;
        let now = self.park_commit(ticket, by, admin)?;
        if now.park_seq != park.park_seq || now.taker != park.taker {
            return Err(StoreError::Refused {
                ticket,
                reason: format!(
                    "{ticket}'s commit not bundled: its park changed while the bundle was made"
                ),
            });
        }
        let payload = json!({ "commit": commit, "ref": park.reference, "by": by });
        let row = self.append_event(ticket, PARK_BUNDLED, &payload)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }
}

/// The rows after the last release of the ticket.
fn since_release(rows: &[EventRow]) -> &[EventRow] {
    rows.iter()
        .rposition(|row| crate::dispatcher::RELEASES.contains(&row.name.as_str()))
        .map_or(rows, |at| &rows[at + 1..])
}
