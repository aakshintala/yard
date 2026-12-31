//! The owner's typed yes or no (`docs/design/identities.md` section 4;
//! D-1415-1 point 4, D-1415-2, D-1418-1).
//!
//! Holds: Which open keep-list question a reply of only "yes" or "no"
//! answers, and what a role is told of a reply that a card leaves
//! unanswered.
//!
//! Edit it for: What counts as a typed answer. Writing the reply and the
//! answer is the console's (`service/console/writes.rs`).

use super::posts::OWNER;
use super::{Post, PostKind, QuestionBody, Store, StoreError, Topic};

/// The question a typed yes or no answers, and the answer's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedAnswer {
    pub question: Post,
    pub body: String,
}

/// `text` as a plain yes or no: all of it, trimmed, without case or one
/// closing full stop or exclamation mark.
fn yes_or_no(text: &str) -> Option<&'static str> {
    let text = text.trim();
    let text = text.strip_suffix(['.', '!']).unwrap_or(text);
    ["Yes", "No"]
        .into_iter()
        .find(|word| text.eq_ignore_ascii_case(word))
}

/// Whether an option labelled `label` is one for `word`: it is that word, or
/// starts with it and then a comma, a full stop, a colon or a dash (D-1487-1).
/// An en or em dash may follow spaces; a hyphen must, so "No-op" is not "No".
fn says(label: &str, word: &str) -> bool {
    if yes_or_no(label) == Some(word) {
        return true;
    }
    let label = label.trim();
    let Some((start, rest)) = label.split_at_checked(word.len()) else {
        return false;
    };
    let spaced = rest.trim_start();
    start.eq_ignore_ascii_case(word)
        && (rest.starts_with([',', '.', ':'])
            || spaced.starts_with(['–', '—'])
            || (spaced.len() < rest.len() && spaced.starts_with('-')))
}

/// The answer `word` gives `question`: the only option for that word, as a
/// press of it writes it, or the word when the question offers none. None
/// when no option or several are for it.
fn fitting(question: &QuestionBody, word: &str) -> Option<String> {
    if question.options.is_empty() {
        return Some(word.to_string());
    }
    let mut fits = question
        .options
        .iter()
        .filter(|option| yes_or_no(&option.key) == Some(word) || says(&option.label, word));
    match (fits.next(), fits.next()) {
        (Some(option), None) => Some(format!("{}. {}", option.key, option.label)),
        _ => None,
    }
}

/// Whether `post` is a question to the owner with `keep_list` set.
fn keep_list(post: &Post) -> Option<QuestionBody> {
    if post.kind != PostKind::Question || post.addressee != OWNER {
        return None;
    }
    QuestionBody::parse(&post.body)
        .ok()
        .filter(|question| question.keep_list)
}

/// Whether `post` is written by a role: neither the owner nor `yardd`.
fn by_a_role(post: &Post) -> bool {
    post.sender != OWNER && post.sender != super::commitments::YARDD
}

/// The newest post of `topic` a role wrote. A yes or no that names no post
/// answers the open keep-list question only when that post is the question.
fn newest_role_post(topic: &Topic) -> Option<i64> {
    std::iter::once(&topic.root)
        .chain(&topic.replies)
        .filter(|post| by_a_role(post))
        .map(|post| post.id)
        .max()
}

/// The open keep-list questions of `topic`, those `named` picks when given.
fn open_keep_lists(topic: &Topic, named: Option<i64>) -> Vec<(Post, QuestionBody)> {
    std::iter::once(&topic.root)
        .chain(&topic.replies)
        .filter(|post| named.is_none_or(|id| id == post.id))
        .filter_map(|post| keep_list(post).map(|question| (post, question)))
        .filter(|(post, _)| topic.awaits_answer(post))
        .map(|(post, question)| (post.clone(), question))
        .collect()
}

/// How many questions of any kind `topic` holds open for the owner. With two
/// or more, a yes or no that names none is an answer to none.
fn open_questions(topic: &Topic) -> usize {
    topic
        .owed(OWNER)
        .filter(|post| post.kind == PostKind::Question)
        .count()
}

/// Whether `post` is a question to the owner with a card.
fn carded(post: &Post) -> bool {
    post.kind == PostKind::Question && post.addressee == OWNER && post.card.is_some()
}

/// Whether the owner's `reply` was recorded as an answer: the owner's next
/// post in its thread is the answer that reply gives a question there.
fn recorded(reply: &Post, topic: &Topic) -> bool {
    let next = topic
        .replies
        .iter()
        .find(|post| post.id > reply.id && post.sender == OWNER);
    let (Some(word), Some(answer)) = (yes_or_no(&reply.body), next) else {
        return false;
    };
    answer.kind == PostKind::Answer
        && std::iter::once(&topic.root)
            .chain(&topic.replies)
            .find(|post| Some(post.id) == answer.reply_to && post.card.is_none())
            .and_then(keep_list)
            .and_then(|asked| fitting(&asked, word))
            .is_some_and(|body| body == answer.body)
}

impl Store {
    /// The question the owner's reply `text` in the thread of post `thread`
    /// answers: the open keep-list question `named` is, or the only question
    /// open to the owner in the thread when the reply names no post and no role has posted in
    /// the thread since it. None for any other text,
    /// for a choice the question does not offer, and for a question with a
    /// card, which only a button answers.
    pub fn typed_answer(
        &self,
        thread: i64,
        named: Option<i64>,
        text: &str,
    ) -> Result<Option<TypedAnswer>, StoreError> {
        let Some(word) = yes_or_no(text) else {
            return Ok(None);
        };
        let topic = match self.topic(named.unwrap_or(thread)) {
            Ok(topic) if topic.open => topic,
            Ok(_) | Err(StoreError::NoPost(_) | StoreError::NotInTopic(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let open = open_keep_lists(&topic, named);
        let [(question, asked)] = open.as_slice() else {
            return Ok(None);
        };
        if question.card.is_some() || super::outside::outside_question(&question.body) {
            return Ok(None);
        }
        // A role that has posted since the question makes the owner's yes a plain reply.
        // With another question open there, of any kind, it says which to neither.
        if named.is_none()
            && (newest_role_post(&topic) != Some(question.id) || open_questions(&topic) != 1)
        {
            return Ok(None);
        }
        Ok(fitting(asked, word).map(|body| TypedAnswer {
            question: question.clone(),
            body,
        }))
    }

    /// Run `f`, which writes the reply whose answer to `asker`'s question
    /// follows in the same transaction: the reply is sent to each running
    /// session as any post is, and starts nobody through its thread, since
    /// the answer does, so `asker` is started once.
    pub fn before_answer<T>(&self, asker: &str, f: impl FnOnce() -> T) -> T {
        let was = self.answer_follows.replace(Some(asker.to_string()));
        let out = f();
        self.answer_follows.replace(was);
        out
    }

    /// What a role is told beside the owner's `reply` in words to a card
    /// that only a button answers: a question still open, or a recorded
    /// answer still to be confirmed. Of a card question without `keep_list`
    /// it is told only for a yes or no: other words there are the role's to
    /// act on. A yes or no that names no post is stored as a reply to the
    /// root, so it is also told of a card question further down the thread,
    /// and of the thread's newest keep-list question that a role's later post
    /// or another open question kept the reply from answering, whatever was posted after the reply. Of the
    /// note that closed a question it is told that alone
    /// ([`Store::close_line`]).
    pub fn card_still_open(&self, reply: &Post) -> Result<Option<String>, StoreError> {
        if let Some(line) = self.close_line(reply)? {
            return Ok(Some(line.to_string()));
        }
        // A reply whose answer follows is no reply to a card.
        if reply.sender != OWNER
            || reply.kind != PostKind::Post
            || self.answer_follows.borrow().is_some()
        {
            return Ok(None);
        }
        let Some(id) = reply.reply_to.or(reply.topic).filter(|id| *id != reply.id) else {
            return Ok(None);
        };
        let to = self.post(id)?;
        let plain = yes_or_no(&reply.body).is_some();
        if carded(&to) && (plain || keep_list(&to).is_some()) {
            let topic = self.topic(id)?;
            let open = topic.awaits_answer(&to) && !recorded(reply, &topic);
            return Ok(open.then(|| still_open(id)));
        }
        if let Some(note) = self.no_single_option(reply, &to)? {
            return Ok(Some(note));
        }
        if let Some(id) = self.card_below(reply, &to)? {
            return Ok(Some(still_open(id)));
        }
        if plain && to.topic.is_none() {
            let topic = self.topic(id)?;
            // Later posts change neither what the reply answered nor this note.
            let then = topic.before(reply.id);
            let open = open_keep_lists(&then, None);
            let quote = self.quote_of(reply.id)?;
            let quoted = open.iter().any(|(post, _)| Some(post.id) == quote);
            if let Some((question, _)) = open.iter().rev().find(|(post, _)| !carded(post)) {
                let passed_over = then.open
                    && !quoted
                    && (newest_role_post(&then) != Some(question.id) || open_questions(&then) != 1);
                if passed_over {
                    let still = topic.awaits_answer(question);
                    return Ok(Some(waiting_for_a_quote(question.id, still)));
                }
            }
        }
        // The card of a recorded answer ends its detail with the decision.
        let (true, Some(detail)) = (to.sender == super::commitments::YARDD, &to.detail) else {
            return Ok(None);
        };
        let pending = self.pending_answers()?;
        Ok(pending
            .iter()
            .map(|answer| answer.decision.name())
            .find(|name| detail.lines().any(|line| line == name))
            .map(|name| {
                format!(
                    "(yard: this reply approves nothing. {name} is still not confirmed, and only \
                     the button on its card confirms it.)"
                )
            }))
    }

    /// The note for the owner's yes or no `reply` to `to` that would have
    /// answered a keep-list question had one option, and only one, been for
    /// the word.
    fn no_single_option(&self, reply: &Post, to: &Post) -> Result<Option<String>, StoreError> {
        let Some(word) = yes_or_no(&reply.body) else {
            return Ok(None);
        };
        let topic = self.topic(to.id)?;
        // A reply to a post inside the thread names it, quote stored or not.
        let named = self.quote_of(reply.id)?.or(to.topic.map(|_| to.id));
        let then = topic.before(reply.id);
        let open = open_keep_lists(&then, named);
        let [(question, asked)] = open.as_slice() else {
            return Ok(None);
        };
        let addressed = named.is_some()
            || (newest_role_post(&then) == Some(question.id) && open_questions(&then) == 1);
        if !then.open || carded(question) || !addressed || fitting(asked, word).is_some() {
            return Ok(None);
        }
        let state = match topic.awaits_answer(question) {
            true => "is still open",
            false => "was left open by it, and has been settled since",
        };
        Ok(Some(format!(
            "(yard: this reply approves nothing. No single option of question P-{} matched the \
             word {word}: the question {state}.)",
            question.id
        )))
    }

    /// The post that post `id` quotes, if any.
    fn quote_of(&self, id: i64) -> Result<Option<i64>, StoreError> {
        let sql = "SELECT quote FROM posts WHERE id = ?1";
        Ok(self.conn.query_row(sql, [id], |row| row.get(0))?)
    }

    /// The newest open question with a card that was in the thread of `root`
    /// when the owner's yes or no `reply` to the root was written. None when
    /// the reply was recorded as an answer.
    fn card_below(&self, reply: &Post, root: &Post) -> Result<Option<i64>, StoreError> {
        if root.topic.is_some() || yes_or_no(&reply.body).is_none() {
            return Ok(None);
        }
        let topic = self.topic(root.id)?;
        if !topic.open || recorded(reply, &topic) {
            return Ok(None);
        }
        let asked = topic
            .replies
            .iter()
            .rev()
            .find(|post| post.id < reply.id && carded(post) && topic.awaits_answer(post));
        Ok(asked.map(|post| post.id))
    }
}

/// The note for the keep-list question `id` that a role had posted since when
/// the owner replied: a yes must quote it or follow it directly to answer it.
/// `still` is whether it is open now.
fn waiting_for_a_quote(id: i64, still: bool) -> String {
    let state = match still {
        true => "is still open",
        false => "was still open after it, and has been settled since",
    };
    format!(
        "(yard: this reply approves nothing. Question P-{id} {state}: a yes must quote it or \
         follow it directly to answer it.)"
    )
}

/// The note for the open card question `id`.
fn still_open(id: i64) -> String {
    format!(
        "(yard: this reply approves nothing. Question P-{id} is still open, and only a button on \
         its card answers it.)"
    )
}

#[cfg(test)]
mod tests {
    use super::yes_or_no;

    #[test]
    fn unquoted_yes_does_not_scan_answers_for_ordinary_posts() {
        use crate::store::testing::{count_operation, execute, store};
        use crate::store::{NewPost, PostKind};
        fn measure(count: i64) -> (usize, usize) {
            let (mut store, _) = store();
            let root = store
                .new_post(&NewPost {
                    sender: "flywheel".into(),
                    addressee: Some("owner".into()),
                    kind: PostKind::Post,
                    ticket: None,
                    reply_to: None,
                    body: "hello".into(),
                })
                .unwrap();
            execute(
                &store,
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < ?1)
                INSERT INTO posts (at, sender, addressee, kind, reply_to, topic, body)
                SELECT 1000, 'flywheel', 'owner', 'post', ?2, ?2, 'hello' FROM n",
                rusqlite::params![count, root.id],
            );
            super::super::posts::ANSWER_VISITS.with(|visits| visits.set(0));
            let work = count_operation(&mut store);
            assert!(store.typed_answer(root.id, None, "yes").unwrap().is_none());
            let visits = super::super::posts::ANSWER_VISITS.with(|visits| visits.get());
            (visits, work.taken().steps)
        }
        let small = measure(100);
        let large = measure(1000);
        assert!(
            large.0 <= small.0 * 12,
            "reply visits: {small:?} vs {large:?}"
        );
    }

    #[test]
    fn only_a_whole_yes_or_no_matches() {
        for text in ["yes", " YES\n", "Yes.", "yes!"] {
            assert_eq!(yes_or_no(text), Some("Yes"), "{text:?}");
        }
        assert_eq!(yes_or_no("No."), Some("No"));
        for text in [
            "",
            "y",
            "yes, but shorten it",
            "yes?",
            "yes..",
            "\"yes\"",
            "yes no",
        ] {
            assert_eq!(yes_or_no(text), None, "{text:?}");
        }
    }
}
