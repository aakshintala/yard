//! A push that edits a workflow (`docs/design/identities.md`, section 5,
//! D-161-1). The conductor records the head it held back as `push.held`
//! before it parks with `workflow_edit`. New write access, secret use,
//! environments, triggers, repository defaults or uncertainty also ask
//! the owner, as a question with `keep_list` set. An unpark of that park
//! records the push the role made: yardd reads the remote branch's head with
//! its own token, and when it is the held head appends `push.done` before
//! `unparked`. The unpark is refused while the remote branch is elsewhere,
//! and, when an owner question was asked, until its approving answer is
//! recorded.

use std::sync::Arc;

use serde_json::{Value, json};

use super::{EventRow, Held, NewPost, PARK_BUNDLED, PostKind, Store, StoreError, YARDD};
use crate::values::git::Outgoing;
use crate::values::ids::{CommitSha, TicketId};
use crate::values::workflow_edit::WorkflowEdits;

/// The event the conductor appends at `push` before a `workflow_edit` park,
/// with the question in the same transaction: `commit` (the head it did not
/// push), `branch` (the remote branch the push goes to), `remote` (that
/// branch's head as the compare read it, null when the branch was not on the
/// remote; absent in records from before it was kept, which a ruling reads as
/// unknown), `paths` (the workflow paths the push changes), `permissions` (of
/// those, the ones requiring an owner answer) and `question` (the
/// owner's question post, null when none). A later `push.held` with no
/// owner question, or a push that goes through, closes each question an
/// earlier `push.held` since the last `push.done` asked and that is still open,
/// with a `closed` post by `yardd` saying the change was withdrawn.
pub const PUSH_HELD: &str = "push.held";

/// The event the conductor appends at `after_merge` before the `workflow_edit`
/// park a close opens when the commit its save would push changes a workflow
/// (parks.md section 3b): `commit` (the commit the save would have pushed),
/// `reference` (`refs/yard/closed/<ticket>`) and `paths` (the workflow paths it
/// changes).
pub const CLOSE_HELD: &str = "close.held";

/// What `yardd` writes when it closes a `permissions:` question because the
/// ticket's next push holds no `permissions:` change.
const WITHDRAWN: &str = "This permissions change was withdrawn or superseded by a newer push.";

use super::workflow_question::APPROVE;

/// Reads the head of `branch` of `repo` on the remote, as yardd with its own
/// token: `None` when the branch is not there.
pub type BranchHeads = Arc<dyn Fn(&str, &str) -> Result<Option<CommitSha>, String> + Send + Sync>;

/// The ticket record and remote head observed before a release transaction.
pub type WorkflowSnapshot = (Vec<EventRow>, Option<Result<Option<String>, String>>);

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
        remote: Option<&CommitSha>,
        edits: &WorkflowEdits,
    ) -> Result<Option<i64>, StoreError> {
        self.while_held(held, || {
            let [unparked, closing] = crate::values::constants::RELEASES;
            let rows = self.events_named(held.ticket, &[PUSH_HELD, unparked, closing])?;
            let asked = since_release(&rows)
                .iter()
                .rev()
                .find(|row| row.name == PUSH_HELD && row.payload["commit"] == json!(commit))
                .and_then(|row| row.payload["question"].as_i64());
            let question = match (asked, edits.permissions.is_empty()) {
                (Some(asked), _) => Some(asked),
                (None, true) => None,
                (None, false) => {
                    self.withdraw_permissions(held.ticket)?;
                    Some(self.ask_owner(held.ticket, edits)?)
                }
            };
            if edits.permissions.is_empty() {
                self.withdraw_permissions(held.ticket)?;
            }
            let payload = json!({
                "commit": commit,
                "branch": branch,
                "remote": remote,
                "paths": edits.paths,
                "permissions": edits.permissions,
                "question": question,
            });
            self.append_event(held.ticket, PUSH_HELD, &payload)?;
            Ok(question)
        })
    }

    /// Record, under the claim, that a close's save of `commit` to
    /// `reference` is held for a role because it changes `paths`.
    pub fn hold_close(
        &self,
        held: Held<'_>,
        commit: &CommitSha,
        reference: &str,
        paths: &[String],
    ) -> Result<(), StoreError> {
        let payload = json!({ "commit": commit, "reference": reference, "paths": paths });
        self.append_held(held, CLOSE_HELD, &payload).map(drop)
    }

    /// Close, as `yardd`, each `permissions:` question a held push asked
    /// since the ticket's last push that is still open: the ticket's next
    /// push holds no `permissions:` change, so nothing is left to approve
    /// (parks.md section 3b). An answer the owner gave one does not carry
    /// to a later park, which asks again.
    pub fn withdraw_permissions(&self, ticket: TicketId) -> Result<(), StoreError> {
        self.ticket(ticket)?;
        let rows = self.events_named(ticket, &[PUSH_HELD, "push.done"])?;
        let since = rows
            .iter()
            .rposition(|row| row.name == "push.done")
            .map_or(&rows[..], |at| &rows[at + 1..]);
        let mut questions: Vec<i64> = since
            .iter()
            .filter(|row| row.name == PUSH_HELD)
            .filter_map(|row| row.payload["question"].as_i64())
            .collect();
        questions.dedup();
        for question in questions {
            match self.refuse_settled(question) {
                Ok(()) => {
                    self.resolve_topic(question, YARDD, Some(WITHDRAWN))?;
                }
                Err(StoreError::Settled(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// The newest commit held for a park, and the newest release, before
    /// `before`: what says which commit a park holds.
    fn held_records(&self, ticket: TicketId, before: i64) -> Result<Vec<EventRow>, StoreError> {
        let [unparked, closing] = crate::values::constants::RELEASES;
        self.newest_named(ticket, &[unparked, closing, PUSH_HELD, CLOSE_HELD], before)
    }

    /// The commit a `workflow_edit` park holds, for its taker to push: the
    /// held head, or the commit a close's save would have pushed, with the
    /// ref it goes to. Refused when the ticket's open park is not
    /// `workflow_edit`.
    pub fn held_commit(&self, ticket: TicketId) -> Result<(CommitSha, String), StoreError> {
        let rows = self.newest_named(ticket, &super::parks::STOP_RECORDS, i64::MAX)?;
        let refused = |reason: String| StoreError::Refused { ticket, reason };
        let park = since_release(&rows)
            .iter()
            .rfind(|row| row.name == "parked")
            .filter(|row| row.payload["reason"] == "workflow_edit")
            .filter(|_| super::parks::open_stop(&rows).is_some());
        let Some(park) = park else {
            return Err(refused(format!(
                "{ticket} is not parked workflow_edit: only that park holds a commit to bundle"
            )));
        };
        let before = self.held_records(ticket, park.seq)?;
        let held = since_release(&before)
            .iter()
            .rev()
            .find(|row| row.name == PUSH_HELD || row.name == CLOSE_HELD)
            .ok_or_else(|| refused(format!("{ticket}'s workflow_edit park records no commit")))?;
        let commit = CommitSha(
            held.payload["commit"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
        let to = match held.name.as_str() {
            PUSH_HELD => format!(
                "refs/heads/{}",
                held.payload["branch"].as_str().unwrap_or_default()
            ),
            _ => held.payload["reference"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        };
        Ok((commit, to))
    }

    /// [`Store::held_commit`] for `yard park bundle`, asked by `by`: refused
    /// unless `by` is the park's taker. The owner's park is the owner's, and
    /// admin's, which is the owner over SSH.
    pub fn bundle_commit(
        &self,
        ticket: TicketId,
        by: &str,
    ) -> Result<(CommitSha, String), StoreError> {
        let held = self.held_commit(ticket)?;
        let taker = self
            .open_park(ticket)?
            .map(|park| park.addressee)
            .unwrap_or_default();
        let owner = taker == super::posts::OWNER && by == "admin";
        if by != taker && !owner {
            return Err(StoreError::Refused {
                ticket,
                reason: format!(
                    "{ticket}'s workflow_edit park is {taker}'s: only its taker gets the bundle"
                ),
            });
        }
        Ok(held)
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
            addressee: Some(super::OWNER.to_string()),
            kind: PostKind::Question,
            ticket: Some(ticket),
            reply_to: None,
            body: serde_json::to_string(&body)?,
        })?;
        Ok(post.id)
    }

    /// Capture the ticket record and its remote head before starting a write.
    pub fn workflow_snapshot(&self, ticket: TicketId) -> Result<WorkflowSnapshot, StoreError> {
        let rows = self.events(ticket)?;
        let head = self.workflow_heads(ticket, &rows);
        Ok((rows, head))
    }

    /// Recheck the captured record inside the caller's write transaction.
    pub fn recheck_workflow_snapshot(
        &self,
        ticket: TicketId,
        before: &[EventRow],
    ) -> Result<(), StoreError> {
        self.check_workflow_snapshot(ticket, before, &self.events(ticket)?)
    }

    pub fn check_workflow_snapshot(
        &self,
        ticket: TicketId,
        before: &[EventRow],
        after: &[EventRow],
    ) -> Result<(), StoreError> {
        if before != after {
            return Err(StoreError::Refused {
                ticket,
                reason: format!(
                    "{ticket}'s park or held push changed while its branch was read; try again"
                ),
            });
        }
        Ok(())
    }

    pub(super) fn workflow_heads(
        &self,
        ticket: TicketId,
        rows: &[EventRow],
    ) -> Option<Result<Option<String>, String>> {
        let open = since_release(rows);
        let park = open.iter().rposition(|row| row.name == "parked")?;
        if open[park].payload["reason"] != "workflow_edit" {
            return None;
        }
        let branch = if open[park].payload["step"] == "after_merge" {
            crate::values::git::closed_ref(ticket)
        } else {
            open[..park]
                .iter()
                .rev()
                .find(|row| row.name == PUSH_HELD)?
                .payload["branch"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        let heads = self.branch_heads.as_ref()?;
        Some(
            self.ticket(ticket)
                .map_err(|e| e.to_string())
                .and_then(|t| heads(&t.repo, &branch).map(|h| h.map(|h| h.0))),
        )
    }

    /// What releasing a workflow park appends before `unparked`. The head
    /// was read before the transaction; approval is checked in it. A ruling
    /// at the old remote head sends the change back, and a held close refuses
    /// a ruling (parks.md section 3b).
    pub(super) fn release_workflow_edit(
        &self,
        ticket: TicketId,
        rows: &[EventRow],
        ruling: bool,
        head: &Option<Result<Option<String>, String>>,
    ) -> Result<Vec<(String, Value)>, String> {
        let open = since_release(rows);
        let park = open.iter().rposition(|row| row.name == "parked");
        let Some(park) = park.filter(|&at| open[at].payload["reason"] == "workflow_edit") else {
            return Ok(Vec::new());
        };
        // A close's save: the taker pushes the change to the saved ref, and
        // the close saves again once unparked. A ruling has no builder and
        // no branch head to send the change back to.
        if open[park].payload["step"] == "after_merge" {
            if ruling {
                return Err(format!(
                    "{ticket}'s workflow_edit park was opened by its close, whose save holds a \
                     workflow change: a ruling has no builder to send the change back to, so \
                     the park stays as it is. Either push the change to {} with the \
                     `workflows` token (`yard park bundle {ticket} --out <file>` gives the \
                     commit) and run `yard unpark {ticket}`, so the save can go through; or \
                     `yard park move {ticket} --to <role> --why <text>` to a role that can",
                    crate::values::git::closed_ref(ticket)
                ));
            }
            return Ok(Vec::new());
        }
        let Some(held) = open[..park].iter().rev().find(|row| row.name == PUSH_HELD) else {
            return Err(format!(
                "{ticket}'s workflow_edit park records no held push to release"
            ));
        };
        let commit = held.payload["commit"].as_str().unwrap_or_default();
        let branch = held.payload["branch"].as_str().unwrap_or_default();
        let Some(now) = head else {
            return Err(format!(
                "{ticket}'s workflow_edit park is released through yardd, which reads the \
                 remote branch"
            ));
        };
        let now = now.clone()?;
        if now.as_deref() == Some(commit) {
            // The held head is on the remote: the push is recorded and the
            // ticket goes on, with or without a ruling. A ruling here is the
            // reason for the unpark, never a send-back: the change is pushed
            // and a fix job would not undo that (t-1061).
            if let Some(question) = held.payload["question"].as_i64()
                && !self
                    .owner_approved(ticket, question)
                    .map_err(|e| e.to_string())?
            {
                return Err(format!(
                    "{ticket}'s push changes a workflow's `permissions:`: it waits for the \
                     owner's approving answer to question {question}"
                ));
            }
            // As `Event::Pushed` is recorded: the publish node's result.
            return Ok(vec![(
                "push.done".to_string(),
                json!({ "commit": commit, "node": "publish", "outcome": "done" }),
            )]);
        }
        let named = |head: &Option<String>| match head {
            Some(head) => format!("at {head}"),
            None => "absent".to_string(),
        };
        // The remote branch's head at the park: `None` for a record from
        // before it was kept, unknown.
        let at_park = held
            .payload
            .get("remote")
            .map(|remote| remote.as_str().map(str::to_string));
        match at_park {
            Some(at_park) if at_park != now => Err(format!(
                "{ticket}'s branch {branch} is {} on the remote: neither the held head {commit} \
                 nor where it was when the ticket parked ({}). Someone pushed a commit that is \
                 not the parked head: push {commit} with the `workflows` token, or put the \
                 branch back, then unpark",
                named(&now),
                named(&at_park),
            )),
            // Nothing pushed: a ruling sends the change back.
            Some(_) if ruling => Ok(Vec::new()),
            None if ruling => Err(format!(
                "{ticket}'s held push was recorded before yardd kept the remote branch's head, \
                 so a ruling cannot tell whether anything was pushed: push {commit} with the \
                 `workflows` token and unpark, or close the ticket"
            )),
            // A plain unpark, nothing pushed: it cannot go on (t-618).
            _ => Err(format!(
                "{ticket}'s workflow push is not recorded: it waits for the held head {commit} \
                 on the remote, and its branch {branch} is {}. Push {commit} with the \
                 `workflows` token, then unpark; or unpark with a ruling to send it back \
                 without the workflow change",
                named(&now),
            )),
        }
    }

    /// The commit a held close's hand push put on [`closed_ref`], for the
    /// `pushed` of the unpark that follows (identities.md, section 5): the
    /// ref's head on the remote, read by `yardd`, when it is the commit the
    /// close held. `None` when the park is not a held close, nothing is
    /// readable, or the ref is anywhere else; the unpark goes on as before,
    /// since the close saves again once unparked.
    ///
    /// [`closed_ref`]: crate::values::git::closed_ref
    pub(super) fn closed_push_at(
        &self,
        rows: &[EventRow],
        head: &Option<Result<Option<String>, String>>,
    ) -> Option<String> {
        let open = since_release(rows);
        let park = open.iter().rposition(|row| row.name == "parked")?;
        if open[park].payload["reason"] != "workflow_edit"
            || open[park].payload["step"] != "after_merge"
        {
            return None;
        }
        let held = open[..park]
            .iter()
            .rev()
            .find(|row| row.name == CLOSE_HELD)?;
        let commit = held.payload["commit"].as_str()?;
        (head.as_ref()?.as_ref().ok()?.as_deref() == Some(commit)).then(|| commit.to_string())
    }

    pub(super) fn closed_push(&self, ticket: TicketId, rows: &[EventRow]) -> Option<String> {
        let open = since_release(rows);
        let park = open.iter().rposition(|row| row.name == "parked")?;
        if open[park].payload["reason"] != "workflow_edit"
            || open[park].payload["step"] != "after_merge"
        {
            return None;
        }
        let held = open[..park]
            .iter()
            .rev()
            .find(|row| row.name == CLOSE_HELD)?;
        let commit = held.payload["commit"].as_str()?;
        let heads = self.branch_heads.as_ref()?;
        let repo = self.ticket(ticket).ok()?.repo;
        let head = heads(&repo, &crate::values::git::closed_ref(ticket)).ok()??;
        (head.0 == commit).then_some(commit.to_string())
    }

    /// Whether the owner approved the push, where it counts as approval of
    /// a keep-list item (`docs/design/identities.md`, sections 4 and 4a):
    /// the console answer that holds on `question` picks the option that
    /// approves, or a confirmed record in session on `ticket` that holds
    /// approves `permissions` ([`Store::approves`]). A role's or team's
    /// decision, ratified or not, is no owner answer and never counts.
    fn owner_approved(&self, ticket: TicketId, question: i64) -> Result<bool, StoreError> {
        let approve = format!("{APPROVE}. ");
        for answer in self.owner_answers(YARDD)? {
            if answer.post.reply_to == Some(question)
                && answer.approves
                && answer.post.body.starts_with(&approve)
                && (answer.holds || self.workflow_approval_holds(ticket, &answer.post)?)
            {
                return Ok(true);
            }
        }
        self.approves(
            super::AnswerSubject::Ticket(ticket),
            super::KeepItem::Permissions,
        )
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
    /// `workflow_edit`, or `caller` is not the park's taker. `admin` gets
    /// the commit of any `workflow_edit` park while roles run as `yardd`'s
    /// own user (identities.md section 5, D-419-1): their sessions reach the
    /// socket as `admin`. That ends per role, when the role has a live token
    /// bound to its own uid; then `admin` is the owner over SSH and gets
    /// only the owner's park.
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
        let (Some(stop), Some(root)) = (self.kept_stop(ticket)?, self.open_park(ticket)?) else {
            return Err(refuse("it is not parked".to_string()));
        };
        let park = &stop.row;
        let reason = &stop.reason;
        if reason != "workflow_edit" {
            return Err(refuse(format!(
                "it is parked {reason}; only a workflow_edit park holds a commit for its taker \
                 to push"
            )));
        }
        let taker = root.addressee;
        // Admin stands in for a role only while that role shares yardd's uid:
        // a live token of the role bound to another uid ends it (D-419-1).
        let admin_stands_in = admin
            && (taker == super::OWNER
                || !self.role_has_own_uid(&taker, crate::local_effects::own_uid())?);
        if caller != taker && !admin_stands_in {
            return Err(refuse(format!(
                "the park's taker is {taker}, not {caller}; only the taker gets its commit"
            )));
        }
        let before = self.held_records(ticket, park.seq)?;
        // A close's park: the commit is what the close saves.
        if park.payload["step"] == "after_merge" {
            // The commit `close.held` recorded, not a new snapshot: the
            // worktree may have changed since the park.
            let commit = since_release(&before)
                .iter()
                .rev()
                .find(|row| row.name == CLOSE_HELD)
                .and_then(|row| row.payload["commit"].as_str())
                .map(|commit| CommitSha(commit.to_string()))
                .ok_or_else(|| refuse("its close park records no held commit".to_string()))?;
            return Ok(ParkCommit {
                taker,
                park_seq: park.seq,
                outgoing: Outgoing::Commit(commit.clone()),
                held: Some(commit),
                reference: crate::values::git::closed_ref(ticket),
            });
        }
        let Some(held) = since_release(&before)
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

    /// Whether `ticket`'s open park is a `workflow_edit` one a role may
    /// unpark with no reason: the unpark records the push the role made, and
    /// is refused while the held head is not on the remote (t-1061). A held
    /// close's park (at `after_merge`) counts only once the close's commit is
    /// on its ref ([`Store::closed_push`]): its unpark checks nothing, so a
    /// role that pushed nothing gives a reason as for any park.
    pub fn parked_workflow_edit(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let park = self.open_park_event(ticket)?;
        Ok(match park {
            Some(row) if row.payload["reason"] != "workflow_edit" => false,
            Some(row) if row.payload["step"] == "after_merge" => {
                let mut names = vec![CLOSE_HELD];
                names.extend(crate::values::constants::RELEASES);
                let held = self.newest_named(ticket, &names, row.seq)?.pop();
                match held {
                    Some(held) if held.name == CLOSE_HELD => {
                        self.closed_push(ticket, &[held, row]).is_some()
                    }
                    _ => false,
                }
            }
            Some(_) => true,
            None => false,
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
        let payload =
            json!({ "commit": commit, "ref": park.reference, "by": by, "taker": park.taker });
        let row = self.append_event(ticket, PARK_BUNDLED, &payload)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(row)
    }
}

/// The commit of the `push.done` among `events`, which
/// [`Store::release_workflow_edit`] returned: the sha an `unparked` records
/// as `pushed`.
pub(super) fn pushed_commit(events: &[(String, Value)]) -> Option<String> {
    let (_, done) = events.iter().find(|(name, _)| name == "push.done")?;
    done["commit"].as_str().map(str::to_string)
}

/// The rows after the last release of the ticket.
pub(super) fn since_release(rows: &[EventRow]) -> &[EventRow] {
    rows.iter()
        .rposition(|row| crate::values::constants::RELEASES.contains(&row.name.as_str()))
        .map_or(rows, |at| &rows[at + 1..])
}

#[cfg(test)]
mod tests;
