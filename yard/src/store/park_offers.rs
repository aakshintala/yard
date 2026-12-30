//! What the owner's park card offers, from the park's state (t-618). Most
//! parks offer the two controls of [`super::cards::park_controls`]. A
//! `workflow_edit` park cannot go on by a bare continue until its push is
//! recorded (parks.md section 3b), so its card drops that control rather
//! than offer a press `yardd` refuses (D-618-1).

use super::cards::control;
use super::workflow_edits::{PUSH_HELD, since_release};
use super::{EventRow, Store, StoreError};
use crate::values::ids::TicketId;

/// The state of a ticket's open park, as the owner's card draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParkOffer {
    /// Any park a bare continue can end.
    Plain,
    /// A `workflow_edit` park on a held push not yet recorded as done.
    HeldPush,
    /// A held push recorded before the remote branch's head was kept: a
    /// ruling cannot tell whether anything was pushed, so it is refused
    /// (parks.md section 3b), and the card offers only a hand.
    HeldPushUnknown,
    /// A `workflow_edit` park a close's save opened (step `after_merge`).
    HeldClose(TicketId),
}

impl ParkOffer {
    /// The ticket's open park, from its record `rows`.
    pub(crate) fn of(ticket: TicketId, rows: &[EventRow]) -> ParkOffer {
        let open = since_release(rows);
        let Some(park) = open.iter().rposition(|row| row.name == "parked") else {
            return ParkOffer::Plain;
        };
        if open[park].payload["reason"] != "workflow_edit" {
            return ParkOffer::Plain;
        }
        if open[park].payload["step"] == "after_merge" {
            return ParkOffer::HeldClose(ticket);
        }
        if open[park..].iter().any(|row| row.name == "push.done") {
            return ParkOffer::Plain;
        }
        let held = open[..park].iter().rev().find(|row| row.name == PUSH_HELD);
        if held.is_some_and(|row| row.payload.get("remote").is_none()) {
            return ParkOffer::HeldPushUnknown;
        }
        ParkOffer::HeldPush
    }

    /// The held head and its branch, for a park on a held push.
    fn held_head(rows: &[EventRow]) -> Option<(String, String)> {
        let open = since_release(rows);
        let park = open.iter().rposition(|row| row.name == "parked")?;
        let held = open[..park]
            .iter()
            .rev()
            .find(|row| row.name == PUSH_HELD)?;
        let text = |key: &str| held.payload[key].as_str().unwrap_or_default().to_string();
        Some((text("commit"), text("branch")))
    }

    /// The owner's lines on the card: what the park waits on, then each
    /// control with its effect. `None` for the plain controls.
    pub(crate) fn owner_controls(self) -> Option<Vec<String>> {
        let hand = control(
            "Hand to a role",
            "the stop and this thread go to the role you pick, with your reason",
        );
        match self {
            ParkOffer::Plain => None,
            ParkOffer::HeldPush => Some(vec![
                "It cannot simply continue: the push changes a workflow, which needs the \
                 workflows permission, and no push of the held head is recorded yet."
                    .to_string(),
                control(
                    "Send back without the workflow change",
                    "the ticket runs again with your ruling, to make the change without \
                     editing the workflow",
                ),
                hand,
            ]),
            ParkOffer::HeldPushUnknown => Some(vec![
                "It cannot simply continue: the push changes a workflow, which needs the \
                 workflows permission. The park was recorded before yardd kept the remote \
                 branch's head, so it cannot be sent back either: a holder of the permission \
                 pushes the held head and then unparks."
                    .to_string(),
                hand,
            ]),
            ParkOffer::HeldClose(ticket) => Some(vec![
                format!(
                    "It cannot simply continue: the close's save changes a workflow, which \
                     needs the workflows permission. A holder of it pushes the commit to {} \
                     and then unparks.",
                    crate::values::git::closed_ref(ticket)
                ),
                hand,
            ]),
        }
    }

    /// The word the console's park bar draws from (`plain`, `push`,
    /// `close`).
    pub(crate) fn word(self) -> &'static str {
        match self {
            ParkOffer::Plain => "plain",
            ParkOffer::HeldPush => "push",
            ParkOffer::HeldPushUnknown => "unknown",
            ParkOffer::HeldClose(_) => "close",
        }
    }
}

impl Store {
    /// [`ParkOffer::of`] the ticket's record.
    pub(crate) fn park_offer(&self, ticket: TicketId) -> Result<ParkOffer, StoreError> {
        let mut names = super::parks::STOP_RECORDS.to_vec();
        names.extend([PUSH_HELD, "push.done"]);
        let rows = self.events_named(ticket, &names)?;
        let offer = ParkOffer::of(ticket, &rows);
        // The held head already on the remote: the push is done, so a bare
        // continue records it and goes on; a send-back would not stop it.
        if offer == ParkOffer::HeldPush
            && let Some(heads) = &self.branch_heads
            && let Some((commit, branch)) = ParkOffer::held_head(&rows)
        {
            let repo = self.ticket(ticket)?.repo;
            if heads(&repo, &branch)
                .ok()
                .flatten()
                .is_some_and(|head| head.0 == commit)
            {
                return Ok(ParkOffer::Plain);
            }
        }
        Ok(offer)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::OWNER;
    use crate::store::testing::{store, ticket};

    fn park(store: &Store, id: TicketId, reason: &str, step: &str) {
        let payload = json!({"step": step, "reason": reason, "seen": "s", "logs": []});
        store.append_event(id, "parked", &payload).unwrap();
    }

    fn held_push(store: &Store, id: TicketId) {
        let payload = json!({"commit": "a".repeat(40), "branch": "b", "remote": null});
        store.append_event(id, "push.held", &payload).unwrap();
    }

    #[test]
    fn a_park_of_another_reason_is_plain() {
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        park(&store, id, "ci_failed", "ci");
        assert_eq!(store.park_offer(id).unwrap(), ParkOffer::Plain);
        assert_eq!(ParkOffer::Plain.owner_controls(), None);
    }

    #[test]
    fn a_held_push_offers_a_send_back_and_a_hand_but_no_continue() {
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        held_push(&store, id);
        park(&store, id, "workflow_edit", "push");
        let offer = store.park_offer(id).unwrap();
        assert_eq!(offer, ParkOffer::HeldPush);
        assert_eq!(offer.word(), "push");
        let lines = offer.owner_controls().unwrap().join("\n");
        assert!(lines.contains("workflows permission"), "{lines}");
        assert!(
            lines.contains("Send back without the workflow change: "),
            "{lines}"
        );
        assert!(lines.contains("Hand to a role: "), "{lines}");
        assert!(!lines.contains("Let it continue"), "{lines}");
    }

    #[test]
    fn a_held_push_recorded_without_the_remote_offers_only_a_hand() {
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        let payload = json!({"commit": "c1", "branch": "b"});
        store.append_event(id, "push.held", &payload).unwrap();
        park(&store, id, "workflow_edit", "push");
        let offer = store.park_offer(id).unwrap();
        assert_eq!(offer, ParkOffer::HeldPushUnknown);
        assert_eq!(offer.word(), "unknown");
        let lines = offer.owner_controls().unwrap().join("\n");
        assert!(lines.contains("Hand to a role: "), "{lines}");
        assert!(!lines.contains("Let it continue"), "{lines}");
        assert!(!lines.contains("Send back"), "{lines}");
    }

    #[test]
    fn a_held_head_already_on_the_remote_offers_the_plain_continue() {
        let (store, _) = store();
        let heads: crate::store::BranchHeads =
            std::sync::Arc::new(|_, _| Ok(Some(crate::values::ids::CommitSha("c1".into()))));
        let store = store.with_branch_heads(heads);
        let id = ticket(&store, "Fix it", &[]).id;
        let payload = json!({"commit": "c1", "branch": "b", "remote": "c0"});
        store.append_event(id, "push.held", &payload).unwrap();
        park(&store, id, "workflow_edit", "push");
        assert_eq!(store.park_offer(id).unwrap(), ParkOffer::Plain);
    }

    #[test]
    fn a_close_opened_park_offers_only_a_hand_and_names_the_saved_ref() {
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        park(&store, id, "workflow_edit", "after_merge");
        let offer = store.park_offer(id).unwrap();
        assert_eq!(offer, ParkOffer::HeldClose(id));
        assert_eq!(offer.word(), "close");
        let lines = offer.owner_controls().unwrap();
        let text = lines.join("\n");
        assert!(text.contains(&format!("refs/yard/closed/{id}")), "{text}");
        assert!(text.contains("Hand to a role: "), "{text}");
        assert!(
            !text.contains("Let it continue") && !text.contains("Send back"),
            "{text}"
        );
        store
            .move_park(id, OWNER, "flywheel", Some("no grant holder"), || Ok(()))
            .unwrap();
        let root = store.open_park(id).unwrap().unwrap();
        // The controls are in the detail fold, not the text.
        let detail = root.detail.as_deref().unwrap_or_default();
        assert!(detail.contains(&lines[0]), "{detail}");
        assert!(!detail.contains("Let it continue"), "{detail}");
        assert!(!root.body.contains("Hand to a role"), "{}", root.body);
    }

    #[test]
    fn a_park_after_an_unpark_is_read_afresh() {
        let (store, _) = store();
        let id = ticket(&store, "Fix it", &[]).id;
        park(&store, id, "workflow_edit", "after_merge");
        store.unpark(id, OWNER, || Ok(())).unwrap();
        park(&store, id, "ci_failed", "ci");
        assert_eq!(store.park_offer(id).unwrap(), ParkOffer::Plain);
    }

    #[test]
    fn a_plain_unpark_of_a_held_push_names_the_missing_push() {
        let (store, _) = store();
        let heads: crate::store::BranchHeads =
            std::sync::Arc::new(|_, _| Ok(Some(crate::values::ids::CommitSha("c0".into()))));
        let store = store.with_branch_heads(heads);
        let id = ticket(&store, "Fix it", &[]).id;
        let payload = json!({"commit": "c1", "branch": "b", "remote": "c0"});
        store.append_event(id, "push.held", &payload).unwrap();
        park(&store, id, "workflow_edit", "push");
        let error = store.unpark(id, OWNER, || Ok(())).unwrap_err().to_string();
        assert!(error.contains("workflow push is not recorded"), "{error}");
        assert!(
            error.contains("held head c1") && error.contains("at c0"),
            "{error}"
        );
        assert!(store.parked(id).unwrap());
    }

    /// identities.md section 5: a hand push of a held workflow commit is
    /// recorded by the unpark, with the sha `yardd` read on the remote as
    /// `pushed` and the role's `--why` beside it (t-697).
    #[test]
    fn an_unpark_after_a_hand_push_records_the_sha_and_the_why() {
        let (store, _) = store();
        let heads: crate::store::BranchHeads =
            std::sync::Arc::new(|_, _| Ok(Some(crate::values::ids::CommitSha("c1".into()))));
        let store = store.with_branch_heads(heads);
        let id = ticket(&store, "Fix it", &[]).id;
        let payload = json!({"commit": "c1", "branch": "b", "remote": "c0"});
        store.append_event(id, "push.held", &payload).unwrap();
        park(&store, id, "workflow_edit", "push");
        let why = Some("pushed the workflow change by hand");
        let row = store
            .unpark_why(id, "switchyard", false, why, || Ok(()))
            .unwrap();
        assert_eq!(row.name, "unparked");
        assert_eq!(row.payload["pushed"], "c1");
        assert_eq!(row.payload["ruling"], "pushed the workflow change by hand");
    }
}
