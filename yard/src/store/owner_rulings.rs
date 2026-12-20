//! The owner's rulings as one list, `yard read --decisions --owner [--all]`
//! (roles.md, the reads table): every owner answer recorded in session
//! (`owner_session`) and every console answer, each with its state and,
//! once it stops holding, what replaced or ended it. A read: it writes
//! nothing. Whether an answer holds is decided in `owner_said.rs` and
//! `decision_life.rs`; this module only gathers and names.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{DECISION_ENDED, DecisionKind, LifeState, Post, Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// One owner answer as the owner's rulings list it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnerRuling {
    /// `D-<ticket>-<n>` or `D-P<topic>-<n>` for one recorded in session,
    /// `P-<post>` for a console answer.
    pub id: String,
    /// When the owner said it: a console answer when it was posted.
    pub said_at: Timestamp,
    pub ticket: Option<TicketId>,
    /// The root of the topic it answers.
    pub topic: Option<i64>,
    /// `console` or `in_session`.
    pub source: &'static str,
    /// The role that recorded one given in session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_by: Option<String>,
    /// The owner's words, whole.
    pub text: String,
    pub state: LifeState,
    /// The id of the later answer that holds over a `replaced` one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
    /// The role that ended an `ended` one, and why.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_why: Option<String>,
    /// Orders two answers said at the same moment: the post or row id.
    #[serde(skip)]
    rank: i64,
}

impl OwnerRuling {
    /// The subject as a reader sees it: `ticket <id>`, `topic <post>` or `-`.
    pub fn subject(&self) -> String {
        match (self.ticket, self.topic) {
            (Some(ticket), _) => format!("ticket {ticket}"),
            (None, Some(topic)) => format!("topic {topic}"),
            (None, None) => "-".to_string(),
        }
    }

    /// One line: `- <id>, said <time>, <subject>, <source> (<state>): <words>`,
    /// the state naming what replaced or ended it, and a newline, carriage
    /// return or tab in the words shown as `\n`, `\r` or `\t`, never cut.
    pub fn line(&self) -> String {
        let source = match &self.recorded_by {
            Some(role) => format!("in session, recorded by {role}"),
            None => "on the console".to_string(),
        };
        let mut state = self.state.word().to_string();
        if let Some(by) = &self.replaced_by {
            state.push_str(&format!(" by {by}"));
        }
        if let Some(by) = &self.ended_by {
            state.push_str(&format!(" by {by}"));
            if let Some(why) = &self.ended_why {
                state.push_str(&format!(": {why}"));
            }
        }
        format!(
            "- {}, said {}, {}, {source} ({state}): {}",
            self.id,
            super::format_at(self.said_at),
            self.subject(),
            escape(self.text.trim())
        )
    }

    /// Whether `later` is on this one's subject and said after it.
    fn replaceable_by(&self, later: &Candidate) -> bool {
        let same = (self.ticket.is_some() && later.ticket == self.ticket)
            || (self.topic.is_some() && later.topic == self.topic);
        same && later.id != self.id && later.said_at >= self.said_at
    }
}

/// An answer that may have replaced another.
struct Candidate {
    id: String,
    said_at: Timestamp,
    ticket: Option<TicketId>,
    topic: Option<i64>,
    holds: bool,
    /// Not pending, used, expired, ended or retracted.
    live: bool,
}

fn escape(text: &str) -> String {
    text.replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

impl Store {
    /// The owner's rulings, newest said first: with `all` false, every
    /// answer that holds; with `all`, every one, each with its state.
    pub fn owner_rulings(&self, all: bool) -> Result<Vec<OwnerRuling>, StoreError> {
        let mut rulings = Vec::new();
        let mut statement = self.conn.prepare(&format!(
            "SELECT {} FROM posts WHERE sender = ?1 AND kind = 'answer' ORDER BY id",
            super::posts::COLUMNS
        ))?;
        let posts: Vec<Post> = statement
            .query_map([super::OWNER], super::posts::row_post)?
            .collect::<Result<_, _>>()?;
        for post in posts {
            let ticket = match post.topic {
                Some(topic) => self.topic(topic)?.root.ticket,
                None => None,
            };
            let state = match self.console_answer_holds(&post)? {
                true => LifeState::Holds,
                false => LifeState::Replaced,
            };
            rulings.push(OwnerRuling {
                id: format!("P-{}", post.id),
                said_at: post.at,
                ticket,
                topic: post.topic,
                source: "console",
                recorded_by: None,
                text: post.body,
                state,
                replaced_by: None,
                ended_by: None,
                ended_why: None,
                rank: post.id,
            });
        }
        for decision in self.select_decisions("WHERE kind = 'owner_session' ORDER BY id", [])? {
            let answer = self.session_answer(decision)?;
            let decision = answer.decision;
            let (ended_by, ended_why) = match answer.state {
                LifeState::Ended => self
                    .conn
                    .query_row(
                        "SELECT actor, json_extract(payload, '$.why') FROM decision_events
                         WHERE decision = ?1 AND name = ?2 ORDER BY id DESC LIMIT 1",
                        params![answer.record.row, DECISION_ENDED],
                        |row| Ok((Some(row.get(0)?), row.get(1)?)),
                    )
                    .optional()?
                    .unwrap_or((None, None)),
                _ => (None, None),
            };
            rulings.push(OwnerRuling {
                id: decision.name(),
                said_at: decision.said_at.unwrap_or(decision.at),
                ticket: decision.ticket,
                topic: decision.topic,
                source: "in_session",
                recorded_by: decision.recorded_by,
                text: decision.text,
                state: answer.state,
                replaced_by: None,
                ended_by,
                ended_why,
                rank: answer.record.row,
            });
        }
        if all {
            self.name_replacers(&mut rulings)?;
        } else {
            rulings.retain(|ruling| ruling.state == LifeState::Holds);
        }
        rulings.sort_by_key(|ruling| std::cmp::Reverse((ruling.said_at, ruling.rank)));
        Ok(rulings)
    }

    /// Fill `replaced_by` on each replaced ruling: the latest later answer
    /// on its subject that holds, else the latest live one. The owner's
    /// note on a console unpark counts, on its ticket.
    fn name_replacers(&self, rulings: &mut [OwnerRuling]) -> Result<(), StoreError> {
        let mut candidates: Vec<Candidate> = rulings
            .iter()
            .map(|ruling| Candidate {
                id: ruling.id.clone(),
                said_at: ruling.said_at,
                ticket: ruling.ticket,
                topic: ruling.topic,
                holds: ruling.state == LifeState::Holds,
                live: matches!(ruling.state, LifeState::Holds | LifeState::Replaced),
            })
            .collect();
        let owner = super::text(&DecisionKind::Owner)?;
        for note in self.select_decisions("WHERE kind = ?1", [owner])? {
            candidates.push(Candidate {
                id: note.name(),
                said_at: note.at,
                ticket: note.ticket,
                topic: None,
                holds: true,
                live: true,
            });
        }
        for ruling in rulings
            .iter_mut()
            .filter(|ruling| ruling.state == LifeState::Replaced)
        {
            let later = |holds: bool| {
                candidates
                    .iter()
                    .filter(|c| c.live && (c.holds || !holds) && ruling.replaceable_by(c))
                    .max_by_key(|c| c.said_at)
                    .map(|c| c.id.clone())
            };
            ruling.replaced_by = later(true).or_else(|| later(false));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};
    use crate::store::{NewPost, OwnerSaid, PostKind};

    fn said(store: &Store, text: &str, said_at: i64) -> String {
        store
            .record_owner_said(&OwnerSaid {
                ticket: Some(TicketId(1)),
                topic: None,
                text,
                recorded_by: "surveyor",
                said_at: Timestamp(said_at),
            })
            .unwrap()
            .name()
    }

    #[test]
    fn a_replaced_or_ended_ruling_leaves_the_default_list_and_all_names_why() {
        let (store, _) = store();
        ticket(&store, "One", &[]);
        let first = said(&store, "Ship it.", 1);
        let second = said(&store, "Do not ship.\nWait.", 2);
        let third = said(&store, "Use the box.", 3);
        let holding = |all| {
            store
                .owner_rulings(all)
                .unwrap()
                .into_iter()
                .map(|ruling| (ruling.id.clone(), ruling))
                .collect::<Vec<_>>()
        };
        // The later answer on t-1 replaces the earlier ones.
        let ids: Vec<String> = holding(false).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, std::slice::from_ref(&third));
        store.end_decision(&third, "surveyor", "moot").unwrap();
        // With the latest ended, the one before it holds again.
        let listed = holding(false);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].0, second);
        assert_eq!(
            listed[0].1.line(),
            format!(
                "- {second}, said {}, ticket t-1, in session, recorded by surveyor (holds): \
                 Do not ship.\\nWait.",
                crate::store::format_at(Timestamp(2))
            )
        );
        let all = holding(true);
        let ids: Vec<&str> = all.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, [third.as_str(), second.as_str(), first.as_str()]);
        assert_eq!(all[0].1.state, LifeState::Ended);
        assert!(all[0].1.line().contains("(ended by surveyor: moot)"));
        assert_eq!(all[2].1.state, LifeState::Replaced);
        assert_eq!(all[2].1.replaced_by.as_deref(), Some(second.as_str()));
    }

    #[test]
    fn a_console_answer_is_listed_and_a_later_one_replaces_a_ruling() {
        let (store, _) = store();
        ticket(&store, "One", &[]);
        let ruling = said(&store, "Ship it.", 0);
        let question = store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Question,
                ticket: Some(TicketId(1)),
                reply_to: None,
                body: "May I?".into(),
            })
            .unwrap();
        let answer = store
            .new_post(&NewPost {
                sender: "owner".into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question.id),
                body: "No.".into(),
            })
            .unwrap();
        let listed = store.owner_rulings(false).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, format!("P-{}", answer.id));
        assert_eq!(listed[0].source, "console");
        assert_eq!(listed[0].subject(), "ticket t-1");
        assert!(listed[0].line().contains("on the console (holds): No."));
        let all = store.owner_rulings(true).unwrap();
        let replaced = all.iter().find(|r| r.id == ruling).unwrap();
        assert_eq!(replaced.state, LifeState::Replaced);
        assert_eq!(
            replaced.replaced_by.as_deref(),
            Some(format!("P-{}", answer.id).as_str())
        );
    }
}
