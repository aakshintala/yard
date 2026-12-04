//! The board: posts an agent or the owner writes on purpose. A post is not an
//! event and the conductor never reads one.
//!
//! A topic is a root post, a question or a note, and every `reply`, `answer`
//! and `closed` post that replies into it. Each of those carries the root's
//! id in `topic`. A topic is open until an `answer` or a `closed` post is in
//! it.

use rusqlite::{OptionalExtension, Row, params};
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
    Reply,
    Closed,
    /// A commitment fired: written by `yardd` only.
    Due,
    /// A ticket parked: a topic from `yardd` to the park's taker, written
    /// and closed by `yardd` only (`docs/design/parks.md`, section 2).
    Park,
    /// The owner pressed a console button: written by the console only, to
    /// `all`, one plain line. It opens no topic and makes no one owe.
    Action,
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
            PostKind::Reply => "reply",
            PostKind::Closed => "closed",
            PostKind::Due => "due",
            PostKind::Park => "park",
            PostKind::Action => "action",
        }
    }

    /// A question, a note or a park: the kinds that open a topic.
    fn opens_topic(self) -> bool {
        matches!(self, PostKind::Question | PostKind::Note | PostKind::Park)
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
    /// The post this one replies to. A reply's, answer's or close's is in its
    /// topic.
    pub reply_to: Option<i64>,
    /// Kept exactly as written.
    pub body: String,
    /// The root's id, on a reply, answer or close; none on any other post.
    /// Left out of JSON when none, so a post outside a reply keeps the shape
    /// it had before topics.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPost {
    pub sender: String,
    /// Needed for a post that opens no topic. A reply's or answer's is the
    /// other party of its topic; when given, it must be that.
    pub addressee: Option<String>,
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
    /// Only questions whose topic is open.
    pub open_questions: bool,
}

/// The body of a question: a JSON object, checked by `yard post --kind
/// question`. Every other kind's body is plain text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionBody {
    /// A short label: the repo, or a few words.
    pub topic: String,
    /// It asks approval for a keep-list matter.
    pub keep_list: bool,
    /// The question in one sentence.
    pub title: String,
    /// Facts the owner needs.
    pub context: Vec<String>,
    pub options: Vec<QuestionOption>,
    /// The recommendation and why.
    pub recommendation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    /// `A`, `B`, …
    pub key: String,
    pub label: String,
    pub recommended: bool,
    #[serde(rename = "for")]
    pub for_: Vec<String>,
    pub against: Vec<String>,
}

impl QuestionBody {
    /// The body of a question post, or why it is not one.
    pub fn parse(body: &str) -> Result<QuestionBody, String> {
        // Serde reads a struct from an array too, by position; the body is an
        // object, and so is each option.
        let value: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
        let options = value.get("options").and_then(|options| options.as_array());
        let objects = value.is_object()
            && options.is_none_or(|options| options.iter().all(|option| option.is_object()));
        if !objects {
            return Err("the body and each option must be a JSON object, not an array".into());
        }
        serde_json::from_value(value).map_err(|error| error.to_string())
    }
}

/// A root post and the replies, answers and closes in its topic, oldest
/// first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Topic {
    pub root: Post,
    pub replies: Vec<Post>,
    pub open: bool,
    /// Who writes the next post while the topic is open: the party that did
    /// not write the last one, or `all` when the author of a topic for `all`
    /// did. None once closed.
    pub owes: Option<String>,
}

impl Topic {
    fn new(root: Post, replies: Vec<Post>) -> Topic {
        let open = !replies
            .iter()
            .any(|post| matches!(post.kind, PostKind::Answer | PostKind::Closed));
        // Every post in a topic is addressed to the other party of its
        // writer, so the last post's addressee owes the next.
        let last = replies.last().unwrap_or(&root);
        // An open park stays with its taker, whoever writes in it.
        let owes = open.then(|| match root.kind {
            PostKind::Park => root.addressee.clone(),
            _ => last.addressee.clone(),
        });
        Topic {
            root,
            replies,
            open,
            owes,
        }
    }

    /// The party `name` writes to in this topic.
    pub fn other_party(&self, name: &str) -> String {
        other_party(&self.root, name).unwrap_or_else(|_| self.root.sender.clone())
    }
}

/// Who a post by `sender` in the topic of `root` is addressed to. In a topic
/// between two names it is the other one, and no one else may write. In a
/// topic for `all`, anyone may: the author writes to `all` and everyone else
/// to the author.
fn other_party(root: &Post, sender: &str) -> Result<String, StoreError> {
    if root.addressee == "all" {
        return Ok(match sender == root.sender {
            true => "all".to_string(),
            false => root.sender.clone(),
        });
    }
    if sender == root.sender {
        Ok(root.addressee.clone())
    } else if sender == root.addressee {
        Ok(root.sender.clone())
    } else {
        Err(StoreError::NotAParty {
            name: sender.to_string(),
            topic: root.id,
        })
    }
}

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

/// A name that may send: well formed and not `all`.
pub(super) fn check_sender(name: &str) -> Result<(), StoreError> {
    check_name(name)?;
    match name {
        "all" => Err(StoreError::ReservedSender),
        _ => Ok(()),
    }
}

pub(super) const COLUMNS: &str = "id, at, sender, addressee, kind, ticket, reply_to, body, topic";

pub(super) fn row_post(row: &Row<'_>) -> rusqlite::Result<Post> {
    Ok(Post {
        id: row.get(0)?,
        at: Timestamp(row.get(1)?),
        sender: row.get(2)?,
        addressee: row.get(3)?,
        kind: parsed(row, 4)?,
        ticket: row.get::<_, Option<i64>>(5)?.map(TicketId),
        reply_to: row.get(6)?,
        body: row.get(7)?,
        topic: row.get(8)?,
    })
}

impl Store {
    /// Write a post and return it with its id. Fails, writing nothing, on a
    /// bad name, a blank body, an unknown ticket or post, and a reply or
    /// answer the topic rules refuse: one that names no post in a topic (for
    /// an answer, a question's), one on a closed topic, one by someone not a
    /// party to the topic, or one with an addressee other than the other
    /// party. A `closed` post is written by [`Store::close_topic`] only.
    pub fn new_post(&self, new: &NewPost) -> Result<Post, StoreError> {
        check_sender(&new.sender)?;
        if let Some(addressee) = &new.addressee
            && addressee != "all"
        {
            check_name(addressee)?;
        }
        if new.body.trim().is_empty() {
            return Err(StoreError::BlankPost);
        }
        let tx = self.join()?;
        if let Some(ticket) = new.ticket {
            self.ticket(ticket)?;
        }
        let (addressee, topic) = match (new.kind, new.reply_to) {
            (PostKind::Closed, _) => return Err(StoreError::CloseByPost),
            (PostKind::Due, _) => return Err(StoreError::DueByPost),
            (PostKind::Park, _) => return Err(StoreError::ParkByPost),
            (PostKind::Action, _) => return Err(StoreError::ActionByPost),
            (PostKind::Answer, None) => return Err(StoreError::AnswerWithoutQuestion),
            (PostKind::Reply, None) => return Err(StoreError::ReplyWithoutPost),
            (PostKind::Answer | PostKind::Reply, Some(id)) => {
                let root = match (new.kind, self.topic_root(id)) {
                    (PostKind::Answer, Err(StoreError::NotInTopic(_))) => {
                        return Err(StoreError::NotAQuestion(id));
                    }
                    (_, root) => root?,
                };
                self.refuse_closed(root.id)?;
                if new.kind == PostKind::Answer && root.kind != PostKind::Question {
                    return Err(StoreError::NotAQuestion(id));
                }
                // An answer closes the topic, so it follows the close rule.
                if new.kind == PostKind::Answer
                    && root.addressee == "all"
                    && new.sender != root.sender
                {
                    return Err(StoreError::MayNotClose {
                        name: new.sender.clone(),
                        topic: root.id,
                    });
                }
                let derived = other_party(&root, &new.sender)?;
                if let Some(given) = &new.addressee
                    && *given != derived
                {
                    return Err(StoreError::WrongAddressee {
                        given: given.clone(),
                        derived,
                        topic: root.id,
                    });
                }
                (derived, Some(root.id))
            }
            (_, reply_to) => {
                if let Some(id) = reply_to {
                    self.post(id)?;
                }
                let addressee = new.addressee.clone().ok_or(StoreError::NoAddressee)?;
                (addressee, None)
            }
        };
        let post = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: new.sender.clone(),
            addressee,
            kind: new.kind,
            ticket: new.ticket,
            reply_to: new.reply_to,
            body: new.body.clone(),
            topic,
        })?;
        self.fire_on_post(&post)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// Close the topic `id` is in, by appending a `closed` post with `text`
    /// (empty when none) that replies to `id` and carries the root's ticket.
    /// The root's author or its recipient may close a topic between two
    /// names; only the author may close one for `all`. Fails, writing
    /// nothing, on a closed topic and on a post in no topic.
    pub fn close_topic(&self, id: i64, by: &str, text: Option<&str>) -> Result<Post, StoreError> {
        check_sender(by)?;
        let tx = self.join()?;
        let root = self.topic_root(id)?;
        self.refuse_closed(root.id)?;
        // A park's topic lives as long as the park: only `yardd` closes it.
        if root.kind == PostKind::Park && by != super::commitments::YARDD {
            return Err(StoreError::ParkClosedByHand(root.id));
        }
        if root.addressee == "all" && by != root.sender {
            return Err(StoreError::MayNotClose {
                name: by.to_string(),
                topic: root.id,
            });
        }
        let addressee = other_party(&root, by).map_err(|_| StoreError::MayNotClose {
            name: by.to_string(),
            topic: root.id,
        })?;
        let post = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: by.to_string(),
            addressee,
            kind: PostKind::Closed,
            ticket: root.ticket,
            reply_to: Some(id),
            body: text.unwrap_or_default().to_string(),
            topic: Some(root.id),
        })?;
        self.fire_on_post(&post)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// The topic any of its posts is in.
    pub fn topic(&self, id: i64) -> Result<Topic, StoreError> {
        let root = self.topic_root(id)?;
        let replies = self.topic_replies(root.id)?;
        Ok(Topic::new(root, replies))
    }

    /// The open topics `name` takes part in, oldest first. In a topic
    /// between two names, both take part; in one for `all`, the author and
    /// everyone who has written in it.
    pub fn open_topics(&self, name: &str) -> Result<Vec<Topic>, StoreError> {
        self.topics_of(name, true)
    }

    /// The closed topics `name` takes part in, oldest first, as
    /// [`Store::open_topics`] counts taking part.
    pub fn closed_topics(&self, name: &str) -> Result<Vec<Topic>, StoreError> {
        self.topics_of(name, false)
    }

    fn topics_of(&self, name: &str, open: bool) -> Result<Vec<Topic>, StoreError> {
        check_name(name)?;
        // One snapshot for the roots and their replies, so a close that lands
        // between the two reads cannot leave a closed topic in the list.
        let _snapshot = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Deferred,
        )?;
        let roots: Vec<Post> = self
            .conn
            .prepare(
                "SELECT r.id, r.at, r.sender, r.addressee, r.kind, r.ticket, r.reply_to, r.body, r.topic
                 FROM posts r
                 WHERE r.kind IN ('question', 'note', 'park')
                   AND ?2 = NOT EXISTS (SELECT 1 FROM posts c
                                   WHERE c.topic = r.id AND c.kind IN ('answer', 'closed'))
                   AND (r.sender = ?1
                        OR (r.addressee <> 'all' AND r.addressee = ?1)
                        OR (r.addressee = 'all' AND EXISTS
                            (SELECT 1 FROM posts w WHERE w.topic = r.id AND w.sender = ?1)))
                 ORDER BY r.id",
            )?
            .query_map(params![name, open], row_post)?
            .collect::<Result<_, _>>()?;
        roots
            .into_iter()
            .map(|root| Ok(Topic::new(root.clone(), self.topic_replies(root.id)?)))
            .collect()
    }

    /// The root of the topic `id` is in: the post itself when it is a
    /// question or a note, else the one its `topic` names.
    fn topic_root(&self, id: i64) -> Result<Post, StoreError> {
        let post = self.post(id)?;
        match post.topic {
            Some(root) => self.post(root),
            None if post.kind.opens_topic() => Ok(post),
            None => Err(StoreError::NotInTopic(id)),
        }
    }

    fn topic_replies(&self, root: i64) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE topic = ?1 ORDER BY id"
        ))?;
        let rows = statement.query_map([root], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn refuse_closed(&self, root: i64) -> Result<(), StoreError> {
        let closed = self
            .conn
            .query_row(
                "SELECT 1 FROM posts WHERE topic = ?1 AND kind IN ('answer', 'closed') LIMIT 1",
                [root],
                |_| Ok(()),
            )
            .optional()?;
        match closed {
            Some(()) => Err(StoreError::TopicClosed(root)),
            None => Ok(()),
        }
    }

    /// Record a press of a button: an `action` post from `by` (`owner` for
    /// the console) to `all`, about `ticket` when the press named one, whose
    /// body and headline are `line`, one plain line saying what the press
    /// did.
    pub fn action_post(
        &self,
        by: &str,
        ticket: Option<TicketId>,
        line: &str,
    ) -> Result<Post, StoreError> {
        if line.trim().is_empty() || line.contains(['\n', '\r']) {
            return Err(StoreError::BlankPost);
        }
        check_sender(by)?;
        let tx = self.join()?;
        if let Some(ticket) = ticket {
            self.ticket(ticket)?;
        }
        let post = self.insert_post(Post {
            id: 0,
            at: self.now(),
            sender: by.to_string(),
            addressee: "all".to_string(),
            kind: PostKind::Action,
            ticket,
            reply_to: None,
            body: line.to_string(),
            topic: None,
        })?;
        self.conn
            .execute("UPDATE posts SET headline = body WHERE id = ?1", [post.id])?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// The headline stored with a post: `None` for a kind that carries none.
    pub fn post_headline(&self, id: i64) -> Result<Option<String>, StoreError> {
        let headline = self
            .conn
            .query_row("SELECT headline FROM posts WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(headline.flatten())
    }

    /// Insert `post`, ignoring its id, and return it with the id given.
    pub(super) fn insert_post(&self, post: Post) -> Result<Post, StoreError> {
        let id: i64 = self.conn.query_row(
            "INSERT INTO posts (at, sender, addressee, kind, ticket, reply_to, body, topic)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) RETURNING id",
            params![
                post.at.0,
                post.sender,
                post.addressee,
                post.kind.word(),
                post.ticket.map(|ticket| ticket.0),
                post.reply_to,
                post.body,
                post.topic
            ],
            |row| row.get(0),
        )?;
        Ok(Post { id, ..post })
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

    /// The posts a filter selects, oldest first. A question is open while
    /// its topic is.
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
            "SELECT p.id, p.at, p.sender, p.addressee, p.kind, p.ticket, p.reply_to, p.body, p.topic
             FROM posts p
             WHERE (p.addressee = ?1 OR p.addressee = 'all') AND p.id > ?2
               AND (?3 IS NULL OR p.kind = ?3)
               AND (?4 = 0 OR NOT EXISTS
                    (SELECT 1 FROM posts a WHERE a.topic = p.id AND a.kind IN ('answer', 'closed')))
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

    /// Every post from `since` on, whoever it is for, oldest first.
    pub fn posts_since(&self, since: Timestamp) -> Result<Vec<Post>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts WHERE at >= ?1 ORDER BY id"
        ))?;
        let rows = statement.query_map([since.0], row_post)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};

    fn post(sender: &str, addressee: &str, kind: PostKind, body: &str) -> NewPost {
        NewPost {
            sender: sender.to_string(),
            addressee: Some(addressee.to_string()),
            kind,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        }
    }

    fn reply(sender: &str, reply_to: i64, body: &str) -> NewPost {
        NewPost {
            addressee: None,
            reply_to: Some(reply_to),
            ..post(sender, "all", PostKind::Reply, body)
        }
    }

    fn answer(sender: &str, reply_to: i64, body: &str) -> NewPost {
        NewPost {
            kind: PostKind::Answer,
            ..reply(sender, reply_to, body)
        }
    }

    /// Who owes the next post in the topic of `id`, or none once closed.
    fn owes(store: &Store, id: i64) -> Option<String> {
        store.topic(id).unwrap().owes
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
    fn a_reply_goes_to_the_other_party_and_the_one_that_did_not_write_last_owes() {
        let (store, _) = store();
        let root = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "look at t-3"))
            .unwrap();
        assert_eq!(owes(&store, root.id).as_deref(), Some("surveyor"));
        let first = store
            .new_post(&reply("surveyor", root.id, "looked"))
            .unwrap();
        assert_eq!(
            (first.addressee.as_str(), first.topic),
            ("owner", Some(root.id))
        );
        assert_eq!(owes(&store, root.id).as_deref(), Some("owner"));
        let second = store.new_post(&reply("owner", first.id, "and?")).unwrap();
        assert_eq!(second.addressee, "surveyor");
        assert_eq!(owes(&store, root.id).as_deref(), Some("surveyor"));
        // Two posts in a row by one party: the other still owes.
        store.new_post(&reply("owner", root.id, "well?")).unwrap();
        assert_eq!(owes(&store, second.id).as_deref(), Some("surveyor"));
    }

    #[test]
    fn a_reply_to_a_reply_joins_the_roots_topic() {
        let (store, _) = store();
        let root = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let first = store.new_post(&reply("owner", root.id, "why?")).unwrap();
        let second = store
            .new_post(&reply("surveyor", first.id, "deep paths"))
            .unwrap();
        assert_eq!(
            (second.reply_to, second.topic),
            (Some(first.id), Some(root.id))
        );
        let topic = store.topic(second.id).unwrap();
        assert_eq!(topic.root, root);
        assert_eq!(topic.replies, vec![first, second]);
        assert!(topic.open);
        assert_eq!(store.topic(root.id).unwrap(), topic);
    }

    #[test]
    fn only_the_two_parties_may_reply_and_a_given_addressee_must_be_the_other() {
        let (store, _) = store();
        let root = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
            .unwrap();
        assert!(matches!(
            store.new_post(&reply("flywheel", root.id, "me too")),
            Err(StoreError::NotAParty { name, topic }) if name == "flywheel" && topic == root.id
        ));
        let to_self = NewPost {
            addressee: Some("owner".to_string()),
            ..reply("owner", root.id, "x")
        };
        assert!(matches!(
            store.new_post(&to_self),
            Err(StoreError::WrongAddressee { derived, .. }) if derived == "surveyor"
        ));
        let named = NewPost {
            addressee: Some("surveyor".to_string()),
            ..reply("owner", root.id, "x")
        };
        assert_eq!(store.new_post(&named).unwrap().addressee, "surveyor");
        assert_eq!(store.topic(root.id).unwrap().replies.len(), 1);
    }

    #[test]
    fn a_reply_must_name_a_post_in_a_topic_and_closed_is_not_a_post_kind() {
        let (store, _) = store();
        let report = store
            .new_post(&post("owner", "surveyor", PostKind::Report, "done"))
            .unwrap();
        assert!(matches!(
            store.new_post(&reply("surveyor", report.id, "x")),
            Err(StoreError::NotInTopic(id)) if id == report.id
        ));
        assert!(matches!(
            store.new_post(&NewPost {
                reply_to: None,
                ..reply("surveyor", 0, "x")
            }),
            Err(StoreError::ReplyWithoutPost)
        ));
        assert!(matches!(
            store.new_post(&reply("surveyor", 99, "x")),
            Err(StoreError::NoPost(99))
        ));
        assert!(matches!(
            store.new_post(&NewPost {
                kind: PostKind::Closed,
                ..reply("owner", report.id, "x")
            }),
            Err(StoreError::CloseByPost)
        ));
        assert!(matches!(
            store.new_post(&NewPost {
                addressee: None,
                ..post("owner", "all", PostKind::Note, "x")
            }),
            Err(StoreError::NoAddressee)
        ));
        assert!(matches!(
            store.topic(report.id),
            Err(StoreError::NotInTopic(_))
        ));
    }

    #[test]
    fn an_answer_closes_a_question_and_may_name_any_post_in_its_topic() {
        let (store, _) = store();
        let question = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let why = store
            .new_post(&reply("owner", question.id, "why?"))
            .unwrap();
        assert!(matches!(
            store.new_post(&answer("flywheel", why.id, "normal")),
            Err(StoreError::NotAParty { .. })
        ));
        let made = store.new_post(&answer("owner", why.id, "normal")).unwrap();
        assert_eq!(
            (made.addressee.as_str(), made.topic),
            ("surveyor", Some(question.id))
        );
        let topic = store.topic(question.id).unwrap();
        assert!(!topic.open);
        assert_eq!(topic.owes, None);
        let note = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
            .unwrap();
        let in_note = store.new_post(&reply("surveyor", note.id, "y")).unwrap();
        assert!(matches!(
            store.new_post(&answer("owner", in_note.id, "z")),
            Err(StoreError::NotAQuestion(id)) if id == in_note.id
        ));
    }

    #[test]
    fn only_the_author_may_answer_a_question_for_all_because_an_answer_closes() {
        let (store, _) = store();
        let root = store
            .new_post(&post("owner", "all", PostKind::Question, "who?"))
            .unwrap();
        assert!(matches!(
            store.new_post(&answer("lane-t-3", root.id, "me")),
            Err(StoreError::MayNotClose { name, topic }) if name == "lane-t-3" && topic == root.id
        ));
        assert!(store.topic(root.id).unwrap().open);
        let made = store.new_post(&answer("owner", root.id, "none")).unwrap();
        assert_eq!(made.addressee, "all");
        assert!(!store.topic(root.id).unwrap().open);
    }

    #[test]
    fn an_answer_on_a_closed_note_names_the_root_and_says_closed() {
        let (store, _) = store();
        let note = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
            .unwrap();
        let in_note = store.new_post(&reply("surveyor", note.id, "y")).unwrap();
        store.close_topic(note.id, "owner", None).unwrap();
        for target in [note.id, in_note.id] {
            let error = store.new_post(&answer("owner", target, "z")).unwrap_err();
            assert!(matches!(error, StoreError::TopicClosed(id) if id == note.id));
            assert_eq!(error.to_string(), format!("topic {} is closed", note.id));
        }
    }

    #[test]
    fn a_post_outside_a_reply_serialises_without_a_topic_field() {
        let (store, _) = store();
        let root = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let json = serde_json::to_value(&root).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 8, "{json}");
        let reply = store.new_post(&reply("owner", root.id, "why?")).unwrap();
        assert_eq!(serde_json::to_value(&reply).unwrap()["topic"], root.id);
    }

    #[test]
    fn the_author_or_the_recipient_may_close_a_topic_and_no_one_else() {
        let (store, _) = store();
        let one = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "one"))
            .unwrap();
        let two = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "two?"))
            .unwrap();
        assert!(matches!(
            store.close_topic(one.id, "flywheel", None),
            Err(StoreError::MayNotClose { name, topic }) if name == "flywheel" && topic == one.id
        ));
        let by_author = store.close_topic(one.id, "owner", Some("done")).unwrap();
        assert_eq!(
            (
                by_author.kind,
                by_author.addressee.as_str(),
                by_author.body.as_str(),
                by_author.topic
            ),
            (PostKind::Closed, "surveyor", "done", Some(one.id))
        );
        let first = store.new_post(&reply("owner", two.id, "hm")).unwrap();
        let by_recipient = store.close_topic(first.id, "owner", None).unwrap();
        assert_eq!(
            (
                by_recipient.sender.as_str(),
                by_recipient.addressee.as_str(),
                by_recipient.body.as_str(),
                by_recipient.reply_to,
                by_recipient.topic
            ),
            ("owner", "surveyor", "", Some(first.id), Some(two.id))
        );
        for id in [one.id, two.id] {
            let topic = store.topic(id).unwrap();
            assert!(!topic.open && topic.owes.is_none(), "{topic:?}");
        }
    }

    #[test]
    fn every_write_on_a_closed_topic_is_refused_and_names_it() {
        let (store, _) = store();
        let question = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
            .unwrap();
        let answered = store
            .new_post(&answer("owner", question.id, "deep"))
            .unwrap();
        let note = store
            .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
            .unwrap();
        store.close_topic(note.id, "surveyor", None).unwrap();
        let before = store.read_posts(&filter("owner")).unwrap().len();
        for (root, error) in [
            (
                question.id,
                store.new_post(&reply("surveyor", answered.id, "ok")),
            ),
            (
                question.id,
                store.new_post(&answer("owner", question.id, "no")),
            ),
            (question.id, store.close_topic(question.id, "owner", None)),
            (note.id, store.new_post(&reply("owner", note.id, "x"))),
            (note.id, store.close_topic(note.id, "owner", None)),
        ] {
            let error = error.unwrap_err();
            assert!(matches!(error, StoreError::TopicClosed(id) if id == root));
            assert_eq!(error.to_string(), format!("topic {root} is closed"));
        }
        assert_eq!(store.read_posts(&filter("owner")).unwrap().len(), before);
        // A post of another kind may still point at it.
        let pointer = NewPost {
            reply_to: Some(note.id),
            ..post("owner", "surveyor", PostKind::Report, "see")
        };
        assert_eq!(store.new_post(&pointer).unwrap().topic, None);
    }

    #[test]
    fn a_topic_for_all_takes_a_reply_from_anyone_and_only_its_author_closes_it() {
        let (store, _) = store();
        let root = store
            .new_post(&post("owner", "all", PostKind::Question, "who?"))
            .unwrap();
        assert_eq!(owes(&store, root.id).as_deref(), Some("all"));
        let from_lane = store.new_post(&reply("lane-t-3", root.id, "me")).unwrap();
        assert_eq!(from_lane.addressee, "owner");
        assert_eq!(owes(&store, root.id).as_deref(), Some("owner"));
        let from_author = store.new_post(&reply("owner", from_lane.id, "ok")).unwrap();
        assert_eq!(from_author.addressee, "all");
        assert_eq!(owes(&store, root.id).as_deref(), Some("all"));
        assert!(matches!(
            store.close_topic(root.id, "lane-t-3", None),
            Err(StoreError::MayNotClose { .. })
        ));
        let names = |name| -> Vec<i64> {
            let topics = store.open_topics(name).unwrap();
            topics.iter().map(|topic| topic.root.id).collect()
        };
        assert_eq!(names("lane-t-3"), vec![root.id]);
        assert_eq!(names("owner"), vec![root.id]);
        assert!(names("surveyor").is_empty());
        let topic = &store.open_topics("lane-t-3").unwrap()[0];
        assert_eq!(topic.other_party("lane-t-3"), "owner");
        assert_eq!(topic.other_party("owner"), "all");
        let closed = store.close_topic(root.id, "owner", None).unwrap();
        assert_eq!(closed.addressee, "all");
        assert!(names("owner").is_empty());
    }

    #[test]
    fn open_topics_reads_roots_and_replies_in_one_snapshot() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::ports::clock::SystemClock;

        let path =
            std::env::temp_dir().join(format!("yard-topics-snapshot-{}.db", std::process::id()));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
        let mut store = Store::open(&path, Arc::new(SystemClock)).unwrap();
        let root = store
            .new_post(&post("owner", "surveyor", PostKind::Question, "one?"))
            .unwrap();
        // Another connection closes the topic at the k-th progress callback of
        // `open_topics`, for every k the call reaches. A listed topic must be
        // open whatever k is: roots and replies come from one snapshot.
        let other = rusqlite::Connection::open(&path).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let fire_at = Arc::new(AtomicUsize::new(usize::MAX));
        let (counter, target) = (calls.clone(), fire_at.clone());
        let root_id = root.id;
        let _ = store.conn.progress_handler(
            1,
            Some(move || {
                if counter.fetch_add(1, Ordering::SeqCst) + 1 == target.load(Ordering::SeqCst) {
                    other
                        .execute(
                            "INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic)
                             VALUES (0, 'owner', 'surveyor', 'closed', ?1, '', ?1)",
                            [root_id],
                        )
                        .unwrap();
                }
                false
            }),
        );
        assert_eq!(store.open_topics("owner").unwrap().len(), 1);
        let total = calls.load(Ordering::SeqCst);
        assert!(total > 1);
        for k in 1..=total {
            store
                .conn
                .execute("DELETE FROM posts WHERE kind = 'closed'", [])
                .unwrap();
            calls.store(0, Ordering::SeqCst);
            fire_at.store(k, Ordering::SeqCst);
            for topic in store.open_topics("owner").unwrap() {
                assert!(topic.open, "closed topic listed at call {k}: {topic:?}");
                assert!(topic.owes.is_some(), "no one owes at call {k}: {topic:?}");
            }
        }
        fire_at.store(usize::MAX, Ordering::SeqCst);
        drop(store);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn open_topics_are_the_ones_a_name_takes_part_in_oldest_first() {
        let (store, _) = store();
        let t = ticket(&store, "one", &[]).id;
        let first = store
            .new_post(&NewPost {
                ticket: Some(t),
                ..post(
                    "surveyor",
                    "owner",
                    PostKind::Question,
                    "tier?\nlong context",
                )
            })
            .unwrap();
        store
            .new_post(&post("flywheel", "surveyor", PostKind::Note, "not owner's"))
            .unwrap();
        let answered = store
            .new_post(&post("owner", "surveyor", PostKind::Question, "done?"))
            .unwrap();
        store
            .new_post(&answer("surveyor", answered.id, "yes"))
            .unwrap();
        store
            .new_post(&post("owner", "surveyor", PostKind::Report, "not a topic"))
            .unwrap();
        let second = store
            .new_post(&post("owner", "flywheel", PostKind::Note, "merge?"))
            .unwrap();
        store
            .new_post(&reply("flywheel", second.id, "after CI"))
            .unwrap();
        let topics = store.open_topics("owner").unwrap();
        let rows: Vec<_> = topics
            .iter()
            .map(|topic| {
                (
                    topic.root.id,
                    topic.root.kind,
                    topic.root.ticket,
                    topic.other_party("owner"),
                    topic.owes.clone(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    first.id,
                    PostKind::Question,
                    Some(t),
                    "surveyor".to_string(),
                    Some("owner".to_string())
                ),
                (
                    second.id,
                    PostKind::Note,
                    None,
                    "flywheel".to_string(),
                    Some("owner".to_string())
                ),
            ]
        );
    }

    #[test]
    fn a_question_closed_by_close_is_no_longer_an_open_question() {
        let (store, _) = store();
        let question = store
            .new_post(&post("surveyor", "owner", PostKind::Question, "one?"))
            .unwrap();
        let open = PostFilter {
            open_questions: true,
            ..filter("owner")
        };
        store.new_post(&reply("owner", question.id, "hm")).unwrap();
        assert_eq!(store.read_posts(&open).unwrap(), vec![question.clone()]);
        store.close_topic(question.id, "surveyor", None).unwrap();
        assert!(store.read_posts(&open).unwrap().is_empty());
    }

    #[test]
    fn the_action_posts_migration_keeps_a_decision_that_names_a_topic() {
        use crate::ports::clock::fake::FakeClock;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let store = Store {
            conn,
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            routing: Default::default(),
            hints: Default::default(),
        };
        let all = super::super::MIGRATIONS;
        let upto = all
            .iter()
            .position(|(name, _)| name.ends_with("_action_posts"))
            .unwrap();
        store.migrate_with(&all[..upto]).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO posts (at, sender, addressee, kind, body) VALUES
                   (1, 'surveyor', 'owner', 'question', 'which?');
                 INSERT INTO decisions (ticket_id, topic, n, kind, text, at, recorded_by, said_at)
                   VALUES (NULL, 1, 1, 'owner_session', 'this one', 2, 'surveyor', 2);",
            )
            .unwrap();
        store.migrate().unwrap();
        let kept: (i64, i64, String) = store
            .conn
            .query_row("SELECT topic, n, text FROM decisions", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(kept, (1, 1, "this one".to_string()));
        let violations: i64 = store
            .conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
    }

    #[test]
    fn posts_from_before_topics_read_as_topics_with_no_replies() {
        use crate::ports::clock::fake::FakeClock;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let store = Store {
            conn,
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            routing: Default::default(),
            hints: Default::default(),
        };
        let upto = super::super::MIGRATIONS
            .iter()
            .position(|(name, _)| *name == "0013_posts")
            .unwrap();
        store
            .migrate_with(&super::super::MIGRATIONS[..=upto])
            .unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO posts (at, sender, addressee, kind, reply_to, body) VALUES
                   (1, 'surveyor', 'owner', 'question', NULL, 'open?'),
                   (2, 'surveyor', 'owner', 'question', NULL, 'answered?'),
                   (3, 'flywheel', 'surveyor', 'answer', 2, 'yes'),
                   (4, 'owner', 'surveyor', 'note', NULL, 'a note'),
                   (5, 'owner', 'all', 'report', 4, 'about the note');",
            )
            .unwrap();
        store.migrate().unwrap();
        let open = store.topic(1).unwrap();
        assert!(open.open && open.replies.is_empty());
        assert_eq!(open.owes.as_deref(), Some("owner"));
        let answered = store.topic(3).unwrap();
        assert_eq!(answered.root.id, 2);
        assert!(!answered.open);
        assert_eq!(answered.replies[0].topic, Some(2));
        let note = store.topic(4).unwrap();
        assert!(note.open && note.replies.is_empty());
        assert_eq!(store.post(5).unwrap().topic, None);
        let open_questions = store
            .read_posts(&PostFilter {
                open_questions: true,
                ..filter("owner")
            })
            .unwrap();
        assert_eq!(open_questions, vec![open.root]);
        // The rebuilt table still refuses a reply to a post that is not there.
        assert!(
            store
                .conn
                .execute(
                    "INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic)
                     VALUES (6, 'owner', 'surveyor', 'reply', 99, 'x', 99)",
                    [],
                )
                .is_err()
        );
    }

    #[test]
    fn a_question_body_is_an_object_not_a_positional_array() {
        let object = r#"{"topic": "yard", "keep_list": false, "title": "T", "context": [], "options": [{"key": "A", "label": "L", "recommended": true, "for": [], "against": []}], "recommendation": "A"}"#;
        assert!(QuestionBody::parse(object).is_ok());
        let array = r#"["yard", false, "Title", [], [], "A"]"#;
        assert!(QuestionBody::parse(array).is_err());
        let option_array = r#"{"topic": "yard", "keep_list": false, "title": "T", "context": [], "options": [["A", "L", true, [], []]], "recommendation": "A"}"#;
        assert!(QuestionBody::parse(option_array).is_err());
    }
}
