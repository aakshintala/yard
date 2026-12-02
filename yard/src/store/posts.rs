//! The board: posts an agent or the owner writes on purpose. A post is not an
//! event and the conductor never reads one.

use std::time::{Duration, Instant};

use rusqlite::{Row, params};
use serde::{Deserialize, Serialize};

use super::{Store, StoreError, parsed};
use crate::types::{TicketId, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostKind {
    Question,
    Answer,
    Decision,
    Alert,
    Report,
    Note,
}

impl PostKind {
    /// The word the kind is written as: the same word it has in JSON and in
    /// the table.
    pub fn word(self) -> &'static str {
        match self {
            PostKind::Question => "question",
            PostKind::Answer => "answer",
            PostKind::Decision => "decision",
            PostKind::Alert => "alert",
            PostKind::Report => "report",
            PostKind::Note => "note",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Post {
    pub id: i64,
    pub at: Timestamp,
    pub sender: String,
    /// A name, or `all` for everyone.
    pub addressee: String,
    pub kind: PostKind,
    pub ticket: Option<TicketId>,
    /// The post this one replies to. An answer's names a question.
    pub reply_to: Option<i64>,
    /// Kept exactly as written.
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPost {
    pub sender: String,
    pub addressee: String,
    pub kind: PostKind,
    pub ticket: Option<TicketId>,
    pub reply_to: Option<i64>,
    pub body: String,
}

/// Which posts a read returns: those for `addressee` or `all`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostFilter<'a> {
    pub addressee: &'a str,
    /// Only posts with an id above this.
    pub after: i64,
    pub kind: Option<PostKind>,
    /// Only questions that no answer replies to.
    pub open_questions: bool,
}

/// How long a wait sleeps between reads: two a second at most.
const POLL: Duration = Duration::from_millis(500);

/// A name is lowercase letters, digits and hyphens, starting with a letter.
fn check_name(name: &str) -> Result<(), StoreError> {
    let mut chars = name.chars();
    let starts = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    let rest = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    match starts && rest {
        true => Ok(()),
        false => Err(StoreError::BadName(name.to_string())),
    }
}

const COLUMNS: &str = "id, at, sender, addressee, kind, ticket, reply_to, body";

fn row_post(row: &Row<'_>) -> rusqlite::Result<Post> {
    Ok(Post {
        id: row.get(0)?,
        at: Timestamp(row.get(1)?),
        sender: row.get(2)?,
        addressee: row.get(3)?,
        kind: parsed(row, 4)?,
        ticket: row.get::<_, Option<i64>>(5)?.map(TicketId),
        reply_to: row.get(6)?,
        body: row.get(7)?,
    })
}

impl Store {
    /// Write a post and return it with its id. Fails, writing nothing, on a
    /// bad name, a blank body, an unknown ticket or post, and an answer that
    /// does not reply to a question.
    pub fn new_post(&self, new: &NewPost) -> Result<Post, StoreError> {
        check_name(&new.sender)?;
        if new.sender == "all" {
            return Err(StoreError::ReservedSender);
        }
        if new.addressee != "all" {
            check_name(&new.addressee)?;
        }
        if new.body.trim().is_empty() {
            return Err(StoreError::BlankPost);
        }
        let tx = self.transaction()?;
        if let Some(ticket) = new.ticket {
            self.ticket(ticket)?;
        }
        match (new.kind, new.reply_to) {
            (PostKind::Answer, None) => return Err(StoreError::AnswerWithoutQuestion),
            (PostKind::Answer, Some(id)) if self.post(id)?.kind != PostKind::Question => {
                return Err(StoreError::NotAQuestion(id));
            }
            (_, Some(id)) => {
                self.post(id)?;
            }
            (_, None) => {}
        }
        let at = self.now();
        let id: i64 = self.conn.query_row(
            "INSERT INTO posts (at, sender, addressee, kind, ticket, reply_to, body)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING id",
            params![
                at.0,
                new.sender,
                new.addressee,
                new.kind.word(),
                new.ticket.map(|ticket| ticket.0),
                new.reply_to,
                new.body
            ],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok(Post {
            id,
            at,
            sender: new.sender.clone(),
            addressee: new.addressee.clone(),
            kind: new.kind,
            ticket: new.ticket,
            reply_to: new.reply_to,
            body: new.body.clone(),
        })
    }

    /// One post by id, unfiltered.
    pub fn post(&self, id: i64) -> Result<Post, StoreError> {
        let post = self.conn.query_row(
            &format!("SELECT {COLUMNS} FROM posts WHERE id = ?1"),
            [id],
            row_post,
        );
        match post {
            Ok(post) => Ok(post),
            Err(rusqlite::Error::QueryReturnedNoRows) => Err(StoreError::NoPost(id)),
            Err(error) => Err(error.into()),
        }
    }

    /// The posts a filter selects, oldest first. A question with no answer
    /// is open.
    pub fn read_posts(&self, filter: &PostFilter<'_>) -> Result<Vec<Post>, StoreError> {
        if filter.addressee != "all" {
            check_name(filter.addressee)?;
        }
        if filter.open_questions && filter.kind.is_some_and(|kind| kind != PostKind::Question) {
            return Err(StoreError::OpenNotQuestion);
        }
        let kind = match filter.open_questions {
            true => Some(PostKind::Question.word()),
            false => filter.kind.map(PostKind::word),
        };
        let mut statement = self.conn.prepare(
            "SELECT p.id, p.at, p.sender, p.addressee, p.kind, p.ticket, p.reply_to, p.body
             FROM posts p
             WHERE (p.addressee = ?1 OR p.addressee = 'all') AND p.id > ?2
               AND (?3 IS NULL OR p.kind = ?3)
               AND (?4 = 0 OR NOT EXISTS
                    (SELECT 1 FROM posts a WHERE a.reply_to = p.id AND a.kind = 'answer'))
             ORDER BY p.id",
        )?;
        let rows = statement.query_map(
            params![
                filter.addressee,
                filter.after,
                kind,
                i64::from(filter.open_questions)
            ],
            row_post,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Block until a post for `addressee` or `all` has an id above `after`,
    /// and return every such post, oldest first. With no `timeout` it blocks;
    /// at the timeout, or when `gone` reports that the waiter has left, it
    /// returns nothing. It holds no transaction and reads at most twice a
    /// second. The wait is real time, not a stored timestamp, so it takes no
    /// time from the clock.
    pub fn wait_for_posts(
        &self,
        addressee: &str,
        after: i64,
        timeout: Option<Duration>,
        gone: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<Post>, StoreError> {
        let filter = PostFilter {
            addressee,
            after,
            kind: None,
            open_questions: false,
        };
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        loop {
            let posts = self.read_posts(&filter)?;
            if !posts.is_empty() || gone() {
                return Ok(posts);
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Ok(Vec::new());
            }
            std::thread::sleep(POLL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};

    fn post(sender: &str, addressee: &str, kind: PostKind, body: &str) -> NewPost {
        NewPost {
            sender: sender.to_string(),
            addressee: addressee.to_string(),
            kind,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        }
    }

    fn filter(addressee: &str) -> PostFilter<'_> {
        PostFilter {
            addressee,
            after: 0,
            kind: None,
            open_questions: false,
        }
    }

    #[test]
    fn a_post_is_numbered_and_read_back_oldest_first_for_its_addressee_and_all() {
        let (store, _) = store();
        let first = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "one"))
            .unwrap();
        let second = store
            .new_post(&post("owner", "all", PostKind::Alert, "two"))
            .unwrap();
        store
            .new_post(&post("owner", "flywheel", PostKind::Note, "three"))
            .unwrap();
        assert_eq!((first.id, second.id), (1, 2));
        let for_surveyor = store.read_posts(&filter("surveyor")).unwrap();
        assert_eq!(for_surveyor, vec![first.clone(), second.clone()]);
        let after_one = PostFilter {
            after: 1,
            ..filter("surveyor")
        };
        assert_eq!(store.read_posts(&after_one).unwrap(), vec![second]);
        let notes = PostFilter {
            kind: Some(PostKind::Note),
            ..filter("surveyor")
        };
        assert_eq!(store.read_posts(&notes).unwrap(), vec![first]);
    }

    #[test]
    fn a_stored_body_is_kept_exactly_as_given() {
        let (store, _) = store();
        let body = "  two lines\nand a tab\there \n";
        let made = store
            .new_post(&post("owner", "all", PostKind::Note, body))
            .unwrap();
        assert_eq!(store.post(made.id).unwrap().body, body);
    }

    #[test]
    fn a_post_can_name_a_ticket_and_an_unknown_one_is_refused() {
        let (store, _) = store();
        let t = ticket(&store, "one", &[]).id;
        let about = NewPost {
            ticket: Some(t),
            ..post("owner", "all", PostKind::Report, "done")
        };
        assert_eq!(store.new_post(&about).unwrap().ticket, Some(t));
        let missing = NewPost {
            ticket: Some(TicketId(99)),
            ..post("owner", "all", PostKind::Report, "done")
        };
        assert!(matches!(
            store.new_post(&missing),
            Err(StoreError::NoTicket(TicketId(99)))
        ));
        assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 1);
    }

    #[test]
    fn names_must_be_lowercase_words_and_all_cannot_send() {
        let (store, _) = store();
        for bad in ["", "Owner", "1st", "-x", "a_b", "a b", "lane t-12"] {
            assert!(
                matches!(
                    store.new_post(&post("owner", bad, PostKind::Note, "x")),
                    Err(StoreError::BadName(_))
                ),
                "addressee {bad:?}"
            );
            assert!(
                matches!(
                    store.new_post(&post(bad, "all", PostKind::Note, "x")),
                    Err(StoreError::BadName(_))
                ),
                "sender {bad:?}"
            );
        }
        assert!(matches!(
            store.new_post(&post("all", "owner", PostKind::Note, "x")),
            Err(StoreError::ReservedSender)
        ));
        assert!(
            store
                .new_post(&post("lane-t-12", "all", PostKind::Note, "x"))
                .is_ok()
        );
        assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 1);
    }

    #[test]
    fn a_blank_body_is_refused_and_a_body_with_text_is_not_trimmed() {
        let (store, _) = store();
        for blank in ["", "   ", "\n\t \r\n"] {
            assert!(matches!(
                store.new_post(&post("owner", "all", PostKind::Note, blank)),
                Err(StoreError::BlankPost)
            ));
        }
        assert!(store.read_posts(&filter("all")).unwrap().is_empty());
    }

    #[test]
    fn an_answer_replies_to_a_question_and_nothing_else_is_refused() {
        let (store, _) = store();
        let note = store
            .new_post(&post("owner", "all", PostKind::Note, "a note"))
            .unwrap();
        let question = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let answer = |reply_to: Option<i64>| NewPost {
            reply_to,
            ..post("owner", "surveyor", PostKind::Answer, "normal")
        };
        assert!(matches!(
            store.new_post(&answer(None)),
            Err(StoreError::AnswerWithoutQuestion)
        ));
        assert!(matches!(
            store.new_post(&answer(Some(note.id))),
            Err(StoreError::NotAQuestion(id)) if id == note.id
        ));
        assert!(matches!(
            store.new_post(&answer(Some(99))),
            Err(StoreError::NoPost(99))
        ));
        let replied = store.new_post(&answer(Some(question.id))).unwrap();
        assert_eq!(replied.reply_to, Some(question.id));
        let reply_to_note = NewPost {
            reply_to: Some(note.id),
            ..post("surveyor", "all", PostKind::Report, "re the note")
        };
        assert_eq!(
            store.new_post(&reply_to_note).unwrap().reply_to,
            Some(note.id)
        );
        assert!(matches!(
            store.new_post(&NewPost {
                reply_to: Some(99),
                ..post("owner", "all", PostKind::Note, "x")
            }),
            Err(StoreError::NoPost(99))
        ));
        // Only the two posts addressed to all were written; the refused ones left no row.
        assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 2);
    }

    #[test]
    fn a_question_is_open_until_an_answer_replies_to_it() {
        let (store, _) = store();
        let first = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "one?"))
            .unwrap();
        let second = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "two?"))
            .unwrap();
        let open = PostFilter {
            open_questions: true,
            ..filter("owner")
        };
        assert_eq!(
            store.read_posts(&open).unwrap(),
            vec![first.clone(), second.clone()]
        );
        store
            .new_post(&NewPost {
                reply_to: Some(first.id),
                ..post("owner", "surveyor", PostKind::Answer, "yes")
            })
            .unwrap();
        assert_eq!(store.read_posts(&open).unwrap(), vec![second]);
        let not_questions = PostFilter {
            kind: Some(PostKind::Note),
            ..open
        };
        assert!(matches!(
            store.read_posts(&not_questions),
            Err(StoreError::OpenNotQuestion)
        ));
    }

    #[test]
    fn a_post_by_id_is_found_and_an_unknown_one_fails() {
        let (store, _) = store();
        let made = store
            .new_post(&post("owner", "all", PostKind::Note, "hi"))
            .unwrap();
        assert_eq!(store.post(made.id).unwrap(), made);
        assert!(matches!(store.post(42), Err(StoreError::NoPost(42))));
    }

    #[test]
    fn a_wait_returns_at_once_with_posts_already_there_and_at_a_timeout_with_none() {
        let (store, _) = store();
        let mut never_gone = || false;
        assert!(
            store
                .wait_for_posts("owner", 0, Some(Duration::ZERO), &mut never_gone)
                .unwrap()
                .is_empty()
        );
        let made = store
            .new_post(&post("owner", "all", PostKind::Note, "hi"))
            .unwrap();
        let posts = store
            .wait_for_posts("owner", 0, None, &mut never_gone)
            .unwrap();
        assert_eq!(posts, vec![made]);
    }

    #[test]
    fn a_waiter_that_has_gone_returns_without_waiting_for_a_post() {
        let (store, _) = store();
        let mut gone = || true;
        assert!(
            store
                .wait_for_posts("owner", 0, None, &mut gone)
                .unwrap()
                .is_empty()
        );
    }
}
