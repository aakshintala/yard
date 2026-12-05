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

use super::{
    EventRow, Held, NewPost, PostKind, QuestionBody, QuestionOption, Store, StoreError, YARDD,
};
use crate::conductor::WorkflowEdits;
use crate::types::{CommitSha, TicketId};

/// The event the conductor appends before a `workflow_edit` park: `commit`
/// (the head it did not push), `branch` (the remote branch the push goes
/// to), `paths` (the workflow paths the push changes), `permissions` (of
/// those, the ones whose `permissions:` change) and `question` (the owner's
/// question post, null when none).
pub const PUSH_HELD: &str = "push.held";

/// The key of the option of the owner's question that approves the push.
const APPROVE: &str = "A";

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
                (None, false) => Some(self.ask_owner(held.ticket, commit, edits)?),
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

    /// Post the owner's question for a `permissions:` change.
    fn ask_owner(
        &self,
        ticket: TicketId,
        commit: &CommitSha,
        edits: &WorkflowEdits,
    ) -> Result<i64, StoreError> {
        let repo = self.ticket(ticket)?.repo;
        let paths = edits.permissions.join(", ");
        let option = |key: &str, label: &str| QuestionOption {
            key: key.to_string(),
            label: label.to_string(),
            recommended: false,
            for_: Vec::new(),
            against: Vec::new(),
        };
        let body = QuestionBody {
            topic: repo,
            keep_list: true,
            title: format!(
                "May {ticket}'s push of {} change the `permissions:` of {paths}?",
                commit.0
            ),
            context: vec![
                format!("{ticket}'s change edits the workflow permissions of {paths}."),
                "A workflow's permissions set what its token may do in the repo. Yard does \
                 not tell a narrowing from a widening, so every change asks."
                    .to_string(),
                format!(
                    "The holder of the `workflows` grant pushes it once you approve: {}.",
                    edits.paths.join(", ")
                ),
            ],
            options: vec![
                option(APPROVE, "Approve the push"),
                option("B", "Do not approve"),
            ],
            recommendation: format!("Read the change to {paths} at {} first.", commit.0),
        };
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

/// The rows after the last release of the ticket.
fn since_release(rows: &[EventRow]) -> &[EventRow] {
    rows.iter()
        .rposition(|row| crate::dispatcher::RELEASES.contains(&row.name.as_str()))
        .map_or(rows, |at| &rows[at + 1..])
}
