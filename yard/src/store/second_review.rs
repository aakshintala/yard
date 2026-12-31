//! The alert that wakes a repo's `second_review` role when a merge waits on
//! its approval (`docs/design/move.md`, "A second review for named paths";
//! t-1158): one root post from `yardd` to the role per head, keyed by ticket
//! and head, resolved when that head is approved or a new head replaces it.
//!
//! Holds: the alert's card, its key, and the writes that post and resolve it.
//!
//! Edit it for: what the alert says, or when it is posted or resolved.

use super::cards::{Card, fill, first_line, words};
use super::posts::{Post, PostKind};
use super::{Store, StoreError};
use crate::values::ids::{PrNumber, TicketId};

/// What a merge waiting on a role's second review is waiting on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SecondReviewAsk<'a> {
    pub(crate) ticket: TicketId,
    pub(crate) title: &'a str,
    pub(crate) pr: Option<PrNumber>,
    pub(crate) head: &'a str,
    /// The named paths the head's diff touches.
    pub(crate) paths: &'a [String],
    /// The files it changes that change what a required check does.
    pub(crate) check: &'a [String],
    pub(crate) role: &'a str,
}

/// The key of the alert for `ticket` at `head`.
pub(crate) fn second_review_key(ticket: TicketId, head: &str) -> String {
    format!("{}{head}", second_review_prefix(ticket))
}

/// The key of the reminder for `ticket` at `head`: the second-review wait
/// has stood [`LATE_HOURS`] with no approval (t-1227).
pub(crate) fn second_review_late_key(ticket: TicketId, head: &str) -> String {
    format!("{}{head}", late_prefix(ticket))
}

fn late_prefix(ticket: TicketId) -> String {
    format!("second-review-late {ticket} head ")
}

/// Hours a head waits on its second review before the role is reminded.
pub(crate) const LATE_HOURS: i64 = 12;

/// The reminder's card: the same ask, said as late.
pub(crate) fn second_review_late_card(ask: &SecondReviewAsk<'_>) -> Card {
    let mut card = second_review_card(ask);
    let short = &ask.head[..ask.head.len().min(12)];
    card.first = first_line(&[
        words(format!(
            "{} has waited {LATE_HOURS} hours on your second review of ",
            ask.ticket
        )),
        fill(short),
    ]);
    card
}

fn second_review_prefix(ticket: TicketId) -> String {
    format!("second-review {ticket} head ")
}

/// The alert's card: the ticket, PR and head, what the diff touches, and
/// the `yard approve` line to run.
pub(crate) fn second_review_card(ask: &SecondReviewAsk<'_>) -> Card {
    let short = &ask.head[..ask.head.len().min(12)];
    let means = if ask.check.is_empty() {
        format!(
            "Its merge waits for its second review or for your approval \
             of head {}: the diff touches {}.",
            ask.head,
            ask.paths.join(", ")
        )
    } else {
        format!(
            "Its merge waits for your approval of head {}: the diff changes what a \
             required check does ({}).",
            ask.head,
            ask.check.join(", ")
        )
    };
    let mut evidence = vec![format!("Ticket: {} ({})", ask.title.trim(), ask.ticket)];
    if let Some(pr) = ask.pr {
        evidence.push(format!("PR: #{pr}"));
    }
    evidence.push(format!("Head: {}", ask.head));
    if !ask.paths.is_empty() {
        evidence.push(format!("Named paths: {}", ask.paths.join(", ")));
    }
    if !ask.check.is_empty() {
        evidence.push(format!(
            "Changes a required check: {}",
            ask.check.join(", ")
        ));
    }
    Card {
        first: first_line(&[
            words(format!("{} waits on your second review of ", ask.ticket)),
            fill(short),
        ]),
        means,
        act: vec![format!(
            "Read the diff, then approve it: `yard approve {} --head {}`",
            ask.ticket, ask.head
        )],
        controls: Vec::new(),
        evidence,
        detail: None,
        key: None,
    }
}

impl Store {
    /// Post the late reminder for `ask` to its role, once per ticket and
    /// head. Returns the post when it wrote.
    pub(crate) fn second_review_late_alert(
        &self,
        ask: &SecondReviewAsk<'_>,
    ) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        let post = self.card_once(
            PostKind::Alert,
            ask.role,
            Some(ask.ticket),
            &second_review_late_key(ask.ticket, ask.head),
            second_review_late_card(ask),
        )?;
        if let Some(post) = &post {
            self.immediate_alert(post)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// Post the alert for `ask` to its role, as a root that starts the
    /// role's activation, unless one for the same ticket and head was
    /// posted already: the same head never posts twice. An open alert for
    /// another head of the ticket is resolved first, as the head changed.
    /// Returns the post when it wrote.
    pub(crate) fn second_review_alert(
        &self,
        ask: &SecondReviewAsk<'_>,
    ) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        self.resolve_second_reviews(
            ask.ticket,
            Some(ask.head),
            &format!("A new head, {}, replaced this one", ask.head),
        )?;
        let post = self.card_once(
            PostKind::Alert,
            ask.role,
            Some(ask.ticket),
            &second_review_key(ask.ticket, ask.head),
            second_review_card(ask),
        )?;
        if let Some(post) = &post {
            self.immediate_alert(post)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// Resolve every open second-review alert of `ticket` but the one for
    /// the head `keep`, with `why` saying what ended it: its head approved
    /// or replaced. The resolution settles the activation it started.
    pub(crate) fn resolve_second_reviews(
        &self,
        ticket: TicketId,
        keep: Option<&str>,
        why: &str,
    ) -> Result<(), StoreError> {
        let kept = keep.map(|head| second_review_key(ticket, head));
        let kept_late = keep.map(|head| second_review_late_key(ticket, head));
        for (key, root) in self.open_cards_to(None, &second_review_prefix(ticket))? {
            if kept.as_deref() == Some(key.as_str()) {
                continue;
            }
            self.resolve_topic(root, super::commitments::YARDD, Some(why))?;
        }
        for (key, root) in self.open_cards_to(None, &late_prefix(ticket))? {
            if kept_late.as_deref() == Some(key.as_str()) {
                continue;
            }
            self.resolve_topic(root, super::commitments::YARDD, Some(why))?;
        }
        Ok(())
    }

    /// Resolve only the alert for `head` of `ticket`: an approval of one
    /// head must not close the alert a newer head posted meanwhile.
    pub(crate) fn resolve_second_review_of(
        &self,
        ticket: TicketId,
        head: &str,
        why: &str,
    ) -> Result<(), StoreError> {
        for (key, prefix) in [
            (
                second_review_key(ticket, head),
                second_review_prefix(ticket),
            ),
            (second_review_late_key(ticket, head), late_prefix(ticket)),
        ] {
            for (found, root) in self.open_cards_to(None, &prefix)? {
                if found == key {
                    self.resolve_topic(root, super::commitments::YARDD, Some(why))?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{new_ticket, store};
    use crate::store::{Activating, ActivationState, EndReason, Ended, Exit};

    /// A store whose surveyor takes activations.
    fn activating(store: Store) -> Store {
        let mut routing = crate::store::testing::team();
        routing.activating.insert(
            "surveyor".to_string(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 3,
                max_tokens_per_day: Some(1_000_000),
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
        store.with_routing(routing)
    }

    fn ask<'a>(ticket: TicketId, head: &'a str, check: &'a [String]) -> SecondReviewAsk<'a> {
        SecondReviewAsk {
            ticket,
            title: "Change the workflow",
            pr: Some(PrNumber(7)),
            head,
            paths: &[],
            check,
            role: "surveyor",
        }
    }

    /// One alert per head, a root that starts one activation; a new head
    /// resolves the old one's.
    #[test]
    fn one_alert_per_head_and_a_new_head_resolves_the_old() {
        let (store, _clock) = store();
        let store = activating(store);
        let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
        let check = vec![".github/workflows/ci.yml".to_string()];
        let first = store
            .second_review_alert(&ask(ticket, "abc", &check))
            .unwrap()
            .unwrap();
        assert_eq!(first.kind, PostKind::Alert);
        assert_eq!(first.addressee, "surveyor");
        // The PR evidence may be past the template's lines, in the detail.
        let whole = format!(
            "{}\n{}",
            first.body,
            first.detail.clone().unwrap_or_default()
        );
        assert!(whole.contains("PR: #7"), "{whole}");
        assert!(whole.contains("yard approve"), "{whole}");
        crate::store::cards::tests::assert_budget("second review", &first.body);
        assert_eq!(
            store
                .second_review_alert(&ask(ticket, "abc", &check))
                .unwrap(),
            None
        );
        let woken = store.activations(Some("surveyor"), None).unwrap();
        assert_eq!(woken.len(), 1);
        assert_eq!(woken[0].subject, format!("post:{}", first.id));

        let second = store
            .second_review_alert(&ask(ticket, "def", &check))
            .unwrap()
            .unwrap();
        assert!(!store.topic(first.id).unwrap().open);
        assert!(store.topic(second.id).unwrap().open);
    }

    /// A new head resolves the old head's late reminder and keeps the new
    /// head's own (t-1227).
    #[test]
    fn a_new_head_resolves_the_old_heads_late_reminder() {
        let (store, _clock) = store();
        let store = activating(store);
        let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
        let check = Vec::new();
        let open = |store: &Store| {
            store
                .open_cards_to(Some("surveyor"), "second-review-late ")
                .unwrap()
                .into_iter()
                .map(|(key, _)| key)
                .collect::<Vec<_>>()
        };
        store
            .second_review_late_alert(&ask(ticket, "abc", &check))
            .unwrap()
            .unwrap();
        assert_eq!(open(&store), vec![second_review_late_key(ticket, "abc")]);
        store
            .second_review_late_alert(&ask(ticket, "def", &check))
            .unwrap()
            .unwrap();
        store
            .second_review_alert(&ask(ticket, "def", &check))
            .unwrap();
        assert_eq!(open(&store), vec![second_review_late_key(ticket, "def")]);
    }

    /// The activation an alert started settles once the alert is resolved
    /// (its head approved), and is unsettled before.
    #[test]
    fn a_resolved_alert_settles_its_activation() {
        let (store, _clock) = store();
        let store = activating(store);
        let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
        let check = vec![".github/workflows/ci.yml".to_string()];
        store
            .second_review_alert(&ask(ticket, "abc", &check))
            .unwrap()
            .unwrap();
        let end = |store: &Store| {
            let row = store
                .activations(Some("surveyor"), None)
                .unwrap()
                .into_iter()
                .find(|row| row.state != ActivationState::Ended)
                .unwrap();
            store
                .end_activation(row.id, Exit::Job { succeeded: true }, &Ended::default())
                .unwrap()
                .end_reason
        };
        assert_eq!(end(&store), Some(EndReason::Unsettled));
        store
            .resolve_second_reviews(ticket, None, "surveyor approved abc")
            .unwrap();
        assert_eq!(end(&store), Some(EndReason::Settled));
    }

    /// Approving an old head resolves only that head's alert.
    #[test]
    fn resolving_one_head_leaves_a_newer_heads_alert_open() {
        let (store, _clock) = store();
        let store = activating(store);
        let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
        let check = vec![".github/workflows/ci.yml".to_string()];
        let old = store
            .second_review_alert(&ask(ticket, "abc", &check))
            .unwrap()
            .unwrap();
        // A newer head's alert posted while the old head's approval lands.
        let new = store
            .card_once(
                PostKind::Alert,
                "surveyor",
                Some(ticket),
                &second_review_key(ticket, "def"),
                second_review_card(&ask(ticket, "def", &check)),
            )
            .unwrap()
            .unwrap();
        store
            .resolve_second_review_of(ticket, "abc", "approved")
            .unwrap();
        assert!(!store.topic(old.id).unwrap().open);
        assert!(store.topic(new.id).unwrap().open);
    }
}
