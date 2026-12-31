//! The owner's yes to a merge as data (`docs/design/repo-policy.md` section
//! 4, "What is recorded"): the `merge_approvals` rows and the five
//! `approval.*` events. Each write is one transaction, or joins the caller's.
//! Nothing outside the tests calls it yet: the route and the merge step are
//! not built.
//!
//! Holds: ask, give, carry, decline and withdraw, and the read of a ticket's
//! newest row.
//!
//! Edit it for: what moves a row between its states, or what an event says.
//! `yard approve` (a role's second review) is never read or written here.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::posts::PostKind;
use super::{OWNER, Store, StoreError, TicketState};
use crate::values::ids::{PrNumber, TicketId};

/// `{question, head}`: a card asks for a yes to `head`.
pub(crate) const APPROVAL_ASKED: &str = "approval.asked";
/// `{question, head, signed}`: the owner's yes.
pub(crate) const APPROVAL_GIVEN: &str = "approval.given";
/// `{question, from, to}`: the card or yes moved to another head.
pub(crate) const APPROVAL_CARRIED: &str = "approval.carried";
/// `{question, head, how, note}`: `how` is `closed` or `dismissed`, `note`
/// the closing note's post id or null.
pub(crate) const APPROVAL_DECLINED: &str = "approval.declined";
/// `{question, head, why}`: `why` is `head_changed`, `rules_changed`,
/// `closed` or `merged_elsewhere`.
pub(crate) const APPROVAL_WITHDRAWN: &str = "approval.withdrawn";

/// The most an earlier card's reason keeps, in characters.
const WHY_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApprovalState {
    Open,
    Approved,
    Declined,
    Withdrawn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MergeApproval {
    pub(crate) id: i64,
    pub(crate) ticket: TicketId,
    pub(crate) pr: PrNumber,
    pub(crate) question: i64,
    /// The head the yes is asked for or holds for; a carry moves it.
    pub(crate) head: String,
    /// The head the card names, which a press is for.
    pub(crate) asked_head: String,
    pub(crate) state: ApprovalState,
    /// Why it was declined or withdrawn, in one line.
    pub(crate) why: Option<String>,
    /// The label of the passkey or session that gave the yes.
    pub(crate) given_by: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Declined {
    Closed,
    Dismissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Withdrawn {
    HeadChanged,
    RulesChanged,
    Closed,
    MergedElsewhere,
}

impl Withdrawn {
    fn word(self) -> &'static str {
        match self {
            Withdrawn::HeadChanged => "head_changed",
            Withdrawn::RulesChanged => "rules_changed",
            Withdrawn::Closed => "closed",
            Withdrawn::MergedElsewhere => "merged_elsewhere",
        }
    }

    /// The line the next card shows under "Asked before".
    fn line(self, approved: bool) -> &'static str {
        match self {
            Withdrawn::HeadChanged if approved => "The change was edited after your yes",
            Withdrawn::HeadChanged => "The change was edited before you answered",
            Withdrawn::RulesChanged => "The repo's rules changed",
            Withdrawn::Closed => "The ticket was closed",
            Withdrawn::MergedElsewhere => "The change was merged outside yard",
        }
    }
}

fn one_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty());
    line.unwrap_or_default().chars().take(WHY_CHARS).collect()
}

impl Store {
    /// The newest approval row of `ticket`, in any state.
    pub(crate) fn merge_approval(
        &self,
        ticket: TicketId,
    ) -> Result<Option<MergeApproval>, StoreError> {
        self.approval_where("ticket = ?1 ORDER BY id DESC LIMIT 1", ticket.0)
    }

    fn approval_where(
        &self,
        filter: &str,
        value: i64,
    ) -> Result<Option<MergeApproval>, StoreError> {
        let sql = format!(
            "SELECT id, ticket, pr, question, head, state, why, given_by, asked_head
             FROM merge_approvals WHERE {filter}"
        );
        Ok(self
            .conn
            .query_row(&sql, [value], |row| {
                Ok(MergeApproval {
                    id: row.get(0)?,
                    ticket: TicketId(row.get(1)?),
                    pr: PrNumber(row.get(2)?),
                    question: row.get(3)?,
                    head: row.get(4)?,
                    state: match row.get::<_, String>(5)?.as_str() {
                        "open" => ApprovalState::Open,
                        "approved" => ApprovalState::Approved,
                        "declined" => ApprovalState::Declined,
                        _ => ApprovalState::Withdrawn,
                    },
                    why: row.get(6)?,
                    given_by: row.get(7)?,
                    asked_head: row.get(8)?,
                })
            })
            .optional()?)
    }

    /// The row of the card `question`, when it is in one of `states`;
    /// [`StoreError::Settled`] when the card has moved on.
    fn approval_in(
        &self,
        question: i64,
        states: &[ApprovalState],
    ) -> Result<MergeApproval, StoreError> {
        self.approval_where("question = ?1", question)?
            .filter(|row| states.contains(&row.state))
            .ok_or(StoreError::Settled(question))
    }

    /// Record that `question`, the card `yardd` posted to the owner on
    /// `ticket`, asks for a yes to `head`. Refused while the ticket has
    /// another open card.
    pub(crate) fn ask_merge_approval(
        &self,
        ticket: TicketId,
        pr: PrNumber,
        question: i64,
        head: &str,
    ) -> Result<(), StoreError> {
        let refuse = |reason: &str| StoreError::Refused {
            ticket,
            reason: reason.to_string(),
        };
        self.joined(|| {
            if self.ticket(ticket)?.state == TicketState::Closed {
                return Err(StoreError::Closed(ticket));
            }
            let post = self.post(question)?;
            if post.kind != PostKind::Question
                || post.sender != super::commitments::YARDD
                || post.addressee != OWNER
                || post.ticket != Some(ticket)
            {
                return Err(refuse(
                    "a merge card is yardd's own question to the owner on the ticket",
                ));
            }
            if self
                .approval_where("ticket = ?1 AND state = 'open'", ticket.0)?
                .is_some()
            {
                return Err(refuse("the ticket already has an open merge card"));
            }
            self.conn.execute(
                "INSERT INTO merge_approvals (ticket, pr, question, head, asked_head, asked_at, state)
                 VALUES (?1, ?2, ?3, ?4, ?4, ?5, 'open')",
                params![ticket.0, pr.0, question, head, self.now().0],
            )?;
            self.append_event(
                ticket,
                APPROVAL_ASKED,
                &json!({"question": question, "head": head}),
            )?;
            Ok(())
        })
    }

    /// Store the yes to `head`, the one the card names, for the open card
    /// `question`; a carried card's yes holds for the head it moved to. `by` labels the
    /// passkey or session; `signed` says whether a passkey signed it. Only
    /// the owner's press on the card may call this.
    pub(crate) fn give_merge_approval(
        &self,
        question: i64,
        head: &str,
        by: &str,
        signed: bool,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let row = self.approval_in(question, &[ApprovalState::Open])?;
            if self.ticket(row.ticket)?.state == TicketState::Closed {
                return Err(StoreError::Closed(row.ticket));
            }
            if row.asked_head != head {
                return Err(StoreError::Refused {
                    ticket: row.ticket,
                    reason: "the card asks about another head".to_string(),
                });
            }
            self.conn.execute(
                "UPDATE merge_approvals SET state = 'approved', ended_at = ?2, given_by = ?3
                 WHERE id = ?1",
                params![row.id, self.now().0, by],
            )?;
            self.append_event(
                row.ticket,
                APPROVAL_GIVEN,
                &json!({"question": question, "head": head, "signed": signed}),
            )?;
            Ok(())
        })
    }

    /// Move the card or yes of `question` from head `from` to `to`. The
    /// caller has judged that the carry rule holds.
    pub(crate) fn carry_merge_approval(
        &self,
        question: i64,
        from: &str,
        to: &str,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let row =
                self.approval_in(question, &[ApprovalState::Open, ApprovalState::Approved])?;
            if row.head != from {
                return Err(StoreError::Refused {
                    ticket: row.ticket,
                    reason: "the approval has moved to another head".to_string(),
                });
            }
            self.conn.execute(
                "UPDATE merge_approvals SET head = ?2 WHERE id = ?1",
                params![row.id, to],
            )?;
            self.append_event(
                row.ticket,
                APPROVAL_CARRIED,
                &json!({"question": question, "from": from, "to": to}),
            )?;
            Ok(())
        })
    }

    /// The owner closed or dismissed the open card; `note` is the post of a
    /// closing note.
    pub(crate) fn decline_merge_approval(
        &self,
        question: i64,
        how: Declined,
        note: Option<i64>,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let row = self.approval_in(question, &[ApprovalState::Open])?;
            let (word, verb) = match how {
                Declined::Closed => ("closed", "closed"),
                Declined::Dismissed => ("dismissed", "dismissed"),
            };
            let why = match note {
                Some(post) => format!("You {verb} the card: {}", one_line(&self.post(post)?.body)),
                None => format!("You {verb} the card"),
            };
            self.end_approval(&row, "declined", &why)?;
            self.append_event(
                row.ticket,
                APPROVAL_DECLINED,
                &json!({"question": question, "head": row.head, "how": word, "note": note}),
            )?;
            Ok(())
        })
    }

    /// Withdraw the open card, or the yes already given, and take a card
    /// still waiting out of Needs you.
    pub(crate) fn withdraw_merge_approval(
        &self,
        question: i64,
        why: Withdrawn,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let row =
                self.approval_in(question, &[ApprovalState::Open, ApprovalState::Approved])?;
            let line = why.line(row.state == ApprovalState::Approved);
            self.end_approval(&row, "withdrawn", line)?;
            let payload: Value = json!({"question": question, "head": row.head, "why": why.word()});
            self.append_event(row.ticket, APPROVAL_WITHDRAWN, &payload)?;
            match self.withdraw_question(question, super::commitments::YARDD, line) {
                Ok(_) | Err(StoreError::Settled(_)) => Ok(()),
                Err(error) => Err(error),
            }
        })
    }

    fn end_approval(&self, row: &MergeApproval, state: &str, why: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE merge_approvals SET state = ?2, ended_at = ?3, why = ?4 WHERE id = ?1",
            params![row.id, state, self.now().0, why],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use super::*;
    use crate::store::testing::{new_ticket, store};
    use crate::store::{NewPost, is_annotation};
    use crate::values::clock::fake::FakeClock;

    fn card(store: &Store, ticket: TicketId) -> i64 {
        store
            .new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some(OWNER.to_string()),
                kind: PostKind::Question,
                ticket: Some(ticket),
                reply_to: None,
                body: "Ready to merge".to_string(),
            })
            .unwrap()
            .id
    }

    fn events(store: &Store, ticket: TicketId) -> Vec<(String, Value)> {
        store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|row| row.name.starts_with("approval."))
            .map(|row| (row.name, row.payload))
            .collect()
    }

    #[test]
    fn a_yes_is_carried_then_withdrawn_and_each_step_is_recorded() {
        let (store, _clock) = store();
        let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
        let question = card(&store, ticket);
        store
            .ask_merge_approval(ticket, PrNumber(7), question, "a")
            .unwrap();
        let second = card(&store, ticket);
        assert!(
            store
                .ask_merge_approval(ticket, PrNumber(7), second, "a")
                .is_err()
        );
        assert!(
            store
                .give_merge_approval(question, "b", "phone", true)
                .is_err()
        );
        store
            .give_merge_approval(question, "a", "phone", true)
            .unwrap();
        store.carry_merge_approval(question, "a", "b").unwrap();
        store
            .withdraw_merge_approval(question, Withdrawn::HeadChanged)
            .unwrap();
        let row = store.merge_approval(ticket).unwrap().unwrap();
        assert_eq!(row.state, ApprovalState::Withdrawn);
        assert_eq!(row.head, "b");
        assert_eq!(
            row.why.as_deref(),
            Some("The change was edited after your yes")
        );
        assert_eq!(
            events(&store, ticket),
            [
                (APPROVAL_ASKED, json!({"question": question, "head": "a"})),
                (
                    APPROVAL_GIVEN,
                    json!({"question": question, "head": "a", "signed": true})
                ),
                (
                    APPROVAL_CARRIED,
                    json!({"question": question, "from": "a", "to": "b"})
                ),
                (
                    APPROVAL_WITHDRAWN,
                    json!({"question": question, "head": "b", "why": "head_changed"})
                ),
            ]
            .map(|(name, payload)| (name.to_string(), payload))
        );
        assert!(events(&store, ticket).iter().all(|e| is_annotation(&e.0)));
    }

    #[test]
    fn a_withdrawn_or_declined_card_takes_no_yes() {
        let (store, _clock) = store();
        let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
        let first = card(&store, ticket);
        store
            .ask_merge_approval(ticket, PrNumber(7), first, "a")
            .unwrap();
        store
            .withdraw_merge_approval(first, Withdrawn::RulesChanged)
            .unwrap();
        assert!(!store.topic(first).unwrap().open);
        assert!(matches!(
            store.give_merge_approval(first, "a", "phone", false),
            Err(StoreError::Settled(_))
        ));
        let second = card(&store, ticket);
        store
            .ask_merge_approval(ticket, PrNumber(7), second, "a")
            .unwrap();
        store
            .decline_merge_approval(second, Declined::Dismissed, None)
            .unwrap();
        assert!(matches!(
            store.give_merge_approval(second, "a", "phone", false),
            Err(StoreError::Settled(_))
        ));
        let row = store.merge_approval(ticket).unwrap().unwrap();
        assert_eq!(row.state, ApprovalState::Declined);
        assert_eq!(row.why.as_deref(), Some("You dismissed the card"));
        assert_eq!(
            events(&store, ticket).last().unwrap().1,
            json!({"question": second, "head": "a", "how": "dismissed", "note": null})
        );
    }

    #[test]
    fn a_card_is_withdrawn_when_its_ticket_closes_or_merges_elsewhere() {
        let (store, _clock) = store();
        for (why, word) in [
            (Withdrawn::Closed, "closed"),
            (Withdrawn::MergedElsewhere, "merged_elsewhere"),
        ] {
            let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
            let question = card(&store, ticket);
            store
                .ask_merge_approval(ticket, PrNumber(7), question, "a")
                .unwrap();
            store.withdraw_merge_approval(question, why).unwrap();
            assert_eq!(events(&store, ticket).last().unwrap().1["why"], word);
        }
    }

    #[test]
    fn a_press_on_a_carried_card_is_a_yes_to_the_head_it_names() {
        let (store, _clock) = store();
        let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
        let question = card(&store, ticket);
        store
            .ask_merge_approval(ticket, PrNumber(7), question, "a")
            .unwrap();
        store.carry_merge_approval(question, "a", "b").unwrap();
        store
            .give_merge_approval(question, "a", "phone", true)
            .unwrap();
        let row = store.merge_approval(ticket).unwrap().unwrap();
        assert_eq!(
            (row.state, row.head.as_str()),
            (ApprovalState::Approved, "b")
        );
    }

    #[test]
    fn a_press_meeting_a_withdrawal_leaves_the_card_withdrawn() {
        let folder = crate::store::testing::TempDir::new("merge-approval", "withdrawal");
        let path = folder.path().join("yard.db");
        let clock = Arc::new(FakeClock::new(crate::values::ids::Timestamp(1_000)));
        let store = Store::open(&path, clock.clone()).unwrap();
        for _ in 0..20 {
            let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
            let question = card(&store, ticket);
            store
                .ask_merge_approval(ticket, PrNumber(7), question, "a")
                .unwrap();
            let start = Barrier::new(2);
            let pressed = std::thread::scope(|scope| {
                let press = scope.spawn(|| {
                    let other = Store::open(&path, clock.clone()).unwrap();
                    start.wait();
                    other.give_merge_approval(question, "a", "phone", true)
                });
                let other = Store::open(&path, clock.clone()).unwrap();
                start.wait();
                other
                    .withdraw_merge_approval(question, Withdrawn::HeadChanged)
                    .unwrap();
                press.join().unwrap()
            });
            let row = store.merge_approval(ticket).unwrap().unwrap();
            assert_eq!(row.state, ApprovalState::Withdrawn);
            let names: Vec<String> = events(&store, ticket).into_iter().map(|e| e.0).collect();
            match pressed {
                Ok(()) => assert_eq!(names, [APPROVAL_ASKED, APPROVAL_GIVEN, APPROVAL_WITHDRAWN]),
                Err(error) => {
                    assert!(matches!(error, StoreError::Settled(_)), "{error}");
                    assert_eq!(names, [APPROVAL_ASKED, APPROVAL_WITHDRAWN]);
                }
            }
        }
    }

    #[test]
    fn two_presses_at_once_store_one_yes() {
        let folder = crate::store::testing::TempDir::new("merge-approval", "presses");
        let path = folder.path().join("yard.db");
        let clock = Arc::new(FakeClock::new(crate::values::ids::Timestamp(1_000)));
        let store = Store::open(&path, clock.clone()).unwrap();
        let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
        let question = card(&store, ticket);
        store
            .ask_merge_approval(ticket, PrNumber(7), question, "a")
            .unwrap();
        let start = Barrier::new(2);
        let stored = std::thread::scope(|scope| {
            let press = || {
                let other = Store::open(&path, clock.clone()).unwrap();
                start.wait();
                other
                    .give_merge_approval(question, "a", "phone", true)
                    .is_ok()
            };
            let both = [scope.spawn(press), scope.spawn(press)];
            both.map(|press| press.join().unwrap())
        });
        assert_eq!(stored.iter().filter(|ok| **ok).count(), 1);
        assert_eq!(events(&store, ticket).len(), 2);
    }
}
