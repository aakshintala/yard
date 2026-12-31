//! The merge card's content (`docs/design/repo-policy.md` section 4, "The
//! card"), built from yard's own records: the question's text, and a card of
//! one note and one button. Nothing outside the tests calls it yet: asking is
//! not built.
//!
//! Holds: the builder and what its caller tells it of the repo's rules.
//!
//! Edit it for: what the merge card says.

use serde_json::{Value, json};

use super::{Store, StoreError};
use crate::values::ids::TicketId;

/// The repo's rules the card speaks of, as its caller read them.
#[derive(Debug, Clone, Default)]
pub(crate) struct MergeCardRules {
    pub(crate) no_ci: bool,
    /// The repo has yard's own check.
    pub(crate) own_check: bool,
    /// The names of the checks a merge needs on GitHub.
    pub(crate) required_checks: Vec<String>,
    /// Whether the repo asks for a review.
    pub(crate) review: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MergeCard {
    /// The question's text.
    pub(crate) text: String,
    /// The card (`docs/design/console-cards.md`).
    pub(crate) card: Value,
}

impl Store {
    /// The card asking to merge `ticket` at `head`. Refused when the records
    /// do not show what the card would claim: no pull request, checks not
    /// passed on `head`, or a review whose model family is unknown.
    pub(crate) fn build_merge_card(
        &self,
        ticket: TicketId,
        head: &str,
        rules: &MergeCardRules,
    ) -> Result<MergeCard, StoreError> {
        self.reading(|| {
            let refuse = |reason: &str| StoreError::Refused {
                ticket,
                reason: reason.to_string(),
            };
            let row = self.ticket(ticket)?;
            let events = self.events(ticket)?;
            let passed = |name: &str| {
                events
                    .iter()
                    .any(|e| e.name == name && e.payload["commit"] == head)
            };
            let pr = events
                .iter()
                .rev()
                .find(|e| e.name == "open_pr.done")
                .and_then(|e| e.payload["pr"].as_u64())
                .ok_or_else(|| refuse("the ticket has no pull request"))?;
            if rules.own_check && !passed("check.done") {
                return Err(refuse("yard's own check has not passed on this head"));
            }
            let tests = match (rules.no_ci, rules.own_check) {
                (false, _) if !passed("wait_ci.done") => {
                    return Err(refuse("the checks have not passed on this head"));
                }
                (false, _) if rules.required_checks.is_empty() => {
                    "Tests passed: every check on GitHub".to_string()
                }
                (false, _) => format!("Tests passed: {}", rules.required_checks.join(", ")),
                (true, true) => "Tests on this machine passed. This repo has no automatic \
                                 tests on GitHub"
                    .to_string(),
                (true, false) => "This repo has no tests".to_string(),
            };
            let review = if rules.review {
                self.merge_card_review(ticket, &events)?
            } else {
                "This repo asks for no review".to_string()
            };

            let mut text = format!(
                "{ticket} is ready to merge into {}\n\n{tests}\n{review}\n",
                row.repo
            );
            if let Some(before) = self.asked_before(ticket)? {
                text.push_str(&format!("Asked before: {before}\n"));
            }
            text.push_str(&format!(
                "\n[See the changes on GitHub](https://github.com/{}/pull/{pr}/files)",
                row.repo
            ));

            let handoff = self.newest_author_handoff(ticket)?;
            let field = |name: &str| handoff.as_ref().map_or("", |h| h.text(name)).trim();
            let changed = match field("changed") {
                "" => "The author did not say",
                changed => changed,
            };
            let mut note = format!("What the author says changed\n{changed}");
            let weakened = field("weakened");
            let none = weakened.trim_start_matches(['-', '*', ' ']);
            if !weakened.is_empty() && !none.eq_ignore_ascii_case("none") {
                note.push_str(&format!("\n\nWhat was weakened\n{weakened}"));
            }
            let short = head.get(..7).unwrap_or(head);
            let card = json!({
                "v": super::question_card::CARD_VERSION,
                "fields": [{"type": "note", "text": note}],
                "buttons": [{
                    "id": "merge",
                    "label": "Merge",
                    "says": format!("Merge {ticket} at {short}"),
                }],
                "values": {},
            });
            Ok(MergeCard { text, card })
        })
    }

    /// The review line, from the newest review of each kind and the model
    /// families of the jobs that wrote the change.
    fn merge_card_review(
        &self,
        ticket: TicketId,
        events: &[super::EventRow],
    ) -> Result<String, StoreError> {
        let unknown = || StoreError::Refused {
            ticket,
            reason: "no review and author with a known model family is recorded".to_string(),
        };
        let family = |job: i64| -> Result<String, StoreError> {
            let family: Option<String> =
                self.conn
                    .query_row("SELECT family FROM jobs WHERE id = ?1", [job], |row| {
                        row.get(0)
                    })?;
            family.ok_or_else(unknown)
        };
        let mut reviews = std::collections::BTreeMap::new();
        for event in events.iter().filter(|e| e.name == "review.done") {
            let kind = event.payload["kind"].as_str().unwrap_or("code");
            let job = event.payload["job"].as_i64().ok_or_else(unknown)?;
            reviews.insert(kind, job);
        }
        let authors = self
            .author_handoffs(ticket)?
            .iter()
            .map(|handoff| family(handoff.job.0))
            .collect::<Result<Vec<_>, _>>()?;
        if reviews.is_empty() || authors.is_empty() {
            return Err(unknown());
        }
        let mut same = false;
        for job in reviews.into_values() {
            same |= authors.contains(&family(job)?);
        }
        Ok(if same {
            "Reviewed by the same model family, in a fresh session: approved"
        } else {
            "Reviewed by a different model: approved"
        }
        .to_string())
    }

    /// Why the last card that was turned down or withdrawn ended.
    fn asked_before(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(
                "SELECT why FROM merge_approvals
                 WHERE ticket = ?1 AND state IN ('declined', 'withdrawn')
                 ORDER BY id DESC LIMIT 1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::OWNER;
    use crate::store::question_card::QuestionCard;
    use crate::store::testing::{connection, new_ticket, store};
    use crate::store::{NewPost, PostKind, merge_approval::Declined};
    use crate::values::ids::PrNumber;

    const HEAD: &str = "abcdef0123456789";

    fn job(store: &Store, id: i64, family: &str) {
        connection(store)
            .execute(
                "INSERT INTO jobs (id, kind, key, started_at, family, caller)
                 VALUES (?1, 'build', ?1, 1, ?2, 'test')",
                rusqlite::params![id, family],
            )
            .unwrap();
    }

    fn handoff(store: &Store, job: i64, ticket: TicketId, weakened: &str) {
        let form = json!({"changed": "- A widget is refused", "weakened": weakened});
        connection(store)
            .execute(
                "INSERT INTO handoffs (job, ticket, node, outcome, form, at)
                 VALUES (?1, ?2, 'build', 'done', ?3, 1)",
                rusqlite::params![job, ticket.0, form.to_string()],
            )
            .unwrap();
    }

    fn event(store: &Store, ticket: TicketId, name: &str, payload: Value) {
        store.append_event(ticket, name, &payload).unwrap();
    }

    fn ready(weakened: &str) -> (Store, TicketId) {
        let (store, _clock) = store();
        let ticket = store.new_ticket(&new_ticket("t", &[])).unwrap().id;
        job(&store, 1, "one");
        job(&store, 2, "two");
        handoff(&store, 1, ticket, weakened);
        event(&store, ticket, "open_pr.done", json!({"pr": 7}));
        event(
            &store,
            ticket,
            "check.done",
            json!({"job": 1, "commit": HEAD}),
        );
        event(&store, ticket, "wait_ci.done", json!({"commit": HEAD}));
        event(&store, ticket, "review.done", json!({"job": 2}));
        (store, ticket)
    }

    fn rules() -> MergeCardRules {
        MergeCardRules {
            required_checks: vec!["test".to_string(), "lint".to_string()],
            review: true,
            ..MergeCardRules::default()
        }
    }

    #[test]
    fn the_card_holds_the_records_and_one_merge_button() {
        let (store, ticket) = ready("none");
        let built = store.build_merge_card(ticket, HEAD, &rules()).unwrap();
        assert_eq!(
            built.text,
            format!(
                "{ticket} is ready to merge into example/widgets\n\n\
                 Tests passed: test, lint\n\
                 Reviewed by a different model: approved\n\n\
                 [See the changes on GitHub](https://github.com/example/widgets/pull/7/files)"
            )
        );
        assert_eq!(
            built.card,
            json!({
                "v": 1,
                "fields": [{
                    "type": "note",
                    "text": "What the author says changed\n- A widget is refused",
                }],
                "buttons": [{
                    "id": "merge",
                    "label": "Merge",
                    "says": format!("Merge {ticket} at abcdef0"),
                }],
                "values": {},
            })
        );
        QuestionCard::parse_stored(&built.card).unwrap();
    }

    #[test]
    fn each_repo_rule_has_its_own_line() {
        let (store, ticket) = ready("none");
        let text =
            |rules: &MergeCardRules| store.build_merge_card(ticket, HEAD, rules).unwrap().text;
        let mut rules = rules();
        rules.no_ci = true;
        rules.own_check = true;
        assert!(
            text(&rules).contains(
                "Tests on this machine passed. This repo has no automatic tests on GitHub"
            )
        );
        rules.own_check = false;
        rules.review = false;
        let bare = text(&rules);
        assert!(bare.contains("This repo has no tests"), "{bare}");
        assert!(bare.contains("This repo asks for no review"), "{bare}");
        job(&store, 3, "one");
        event(
            &store,
            ticket,
            "review.done",
            json!({"job": 3, "kind": "behaviour"}),
        );
        rules.review = true;
        assert!(
            text(&rules)
                .contains("Reviewed by the same model family, in a fresh session: approved")
        );
    }

    #[test]
    fn a_weakened_test_and_an_earlier_refusal_are_shown() {
        let (store, ticket) = ready("- widget_full deleted");
        let question = store
            .new_post(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some(OWNER.to_string()),
                kind: PostKind::Question,
                ticket: Some(ticket),
                reply_to: None,
                body: "Ready".to_string(),
            })
            .unwrap()
            .id;
        store
            .ask_merge_approval(ticket, PrNumber(7), question, HEAD)
            .unwrap();
        store
            .decline_merge_approval(question, Declined::Closed, None)
            .unwrap();
        let built = store.build_merge_card(ticket, HEAD, &rules()).unwrap();
        assert!(
            built.text.contains("Asked before: You closed the card\n"),
            "{}",
            built.text
        );
        let note = built.card["fields"][0]["text"].as_str().unwrap();
        assert!(note.ends_with("What was weakened\n- widget_full deleted"));
    }

    #[test]
    fn checks_that_passed_on_another_head_make_no_card() {
        let (store, ticket) = ready("none");
        assert!(store.build_merge_card(ticket, "other", &rules()).is_err());
    }
}
