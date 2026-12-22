//! The tickets a post's text names, kept in `post_names`: a row for each
//! ticket a post in a thread names, so the threads naming a ticket are found
//! by a seek per thread, however many of their posts name it.
//!
//! Edit it for: What counts as naming a ticket, or which posts are indexed.

use std::collections::BTreeSet;

use rusqlite::{Connection, params};

use super::*;

impl Store {
    /// Index the ticket names of post `id` again, after a write of its text
    /// or of the thread it is in.
    pub(in crate::store) fn note_names(&self, id: i64) -> Result<(), StoreError> {
        let body: String =
            self.conn
                .query_row("SELECT body FROM posts WHERE id = ?1", [id], |row| {
                    row.get(0)
                })?;
        self.conn
            .execute("DELETE FROM post_names WHERE post = ?1", [id])?;
        index(&self.conn, id, &body)
    }

    /// The roots of the topics holding a post whose text names `ticket` as
    /// `t-<n>` (console-api.md, Amendment 22, "Channels are not tied to
    /// tickets"), oldest first. `t-45` in a post does not name `t-451`.
    pub fn topics_naming(&self, ticket: TicketId) -> Result<Vec<i64>, StoreError> {
        // Each step seeks the next root, past the other posts of this one.
        let mut statement = self.conn.prepare(
            "WITH RECURSIVE named (root) AS (
                 SELECT MIN(root) FROM post_names WHERE ticket = ?1
                 UNION ALL
                 SELECT (SELECT MIN(n.root) FROM post_names n
                         WHERE n.ticket = ?1 AND n.root > named.root)
                 FROM named WHERE named.root IS NOT NULL)
             SELECT root FROM named WHERE root IS NOT NULL",
        )?;
        let rows = statement.query_map([ticket.0], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// Index the posts stored before `post_names` was: its migration's data step.
pub(in crate::store) fn index_stored(conn: &Connection) -> Result<(), StoreError> {
    let mut statement = conn.prepare("SELECT id, body FROM posts WHERE instr(body, 't-') > 0")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        index(conn, row.get(0)?, &row.get::<_, String>(1)?)?;
    }
    Ok(())
}

/// Add a row for each ticket `body`, the text of post `id`, names. None when
/// the post is in no thread, by the rule of [`Store::is_root`].
fn index(conn: &Connection, id: i64, body: &str) -> Result<(), StoreError> {
    for ticket in tickets_named(body) {
        conn.execute(
            "INSERT INTO post_names (ticket, root, post)
             SELECT ?1, COALESCE(p.topic, p.id), p.id FROM posts p
             WHERE p.id = ?2 AND (p.topic IS NOT NULL OR p.kind = 'question'
                 OR (p.kind IN ('post', 'decision', 'alert', 'park')
                     AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = p.id)))",
            params![ticket, id],
        )?;
    }
    Ok(())
}

/// The numbers of the tickets `body` names (`t-<n>`) as a word: not as the
/// start of a longer number, nor inside another word.
fn tickets_named(body: &str) -> BTreeSet<i64> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    body.match_indices("t-")
        .filter_map(|(at, name)| {
            let before = body[..at].chars().next_back();
            let rest = &body[at + name.len()..];
            let end = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            let (digits, after) = rest.split_at(end);
            let named = !before.is_some_and(|c| word(c) || c == '-')
                && !after.chars().next().is_some_and(word)
                // `t-045` is not how `t-45` is written.
                && (digits == "0" || !digits.starts_with('0'));
            named.then(|| digits.parse().ok()).flatten()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    fn say(store: &Store, reply_to: Option<i64>, body: &str) -> i64 {
        let new = NewPost {
            sender: OWNER.to_string(),
            addressee: reply_to.is_none().then(|| "switchyard".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to,
            body: body.to_string(),
        };
        store.new_post(&new).unwrap().id
    }

    #[test]
    fn a_ticket_is_named_as_a_word_only() {
        let named = |body| tickets_named(body).into_iter().collect::<Vec<_>>();
        assert_eq!(named("t-45, (t-46) t-45."), [45, 46]);
        // A combining mark is no letter, so the name after it stands alone.
        assert_eq!(named("e\u{301}t-45"), [45]);
        for body in [
            "xt-45", "ét-45", "-t-45", "_t-45", "t-45x", "t-45_", "t-45é", "t-045", "t-",
        ] {
            assert!(named(body).is_empty(), "{body}");
        }
    }

    #[test]
    fn the_index_follows_new_edited_and_already_stored_posts() {
        let (store, _) = store();
        let first = say(&store, None, "Cafe\u{301}t-45 is named");
        let second = say(&store, None, "Nothing yet");
        say(&store, Some(second), "Now t-45");
        store.action_post(OWNER, None, "Stopped t-45").unwrap();
        let edited = say(&store, None, "On t-46");
        let naming = |n| store.topics_naming(TicketId(n)).unwrap();
        assert_eq!(
            (naming(45), naming(46)),
            (vec![first, second], vec![edited])
        );
        store.edit_post(edited, 1, OWNER, "On t-45").unwrap();
        let all = vec![first, second, edited];
        assert_eq!((naming(45), naming(46)), (all.clone(), vec![]));
        // A thread split out of its Direct conversation takes its names along.
        let standing = store.open_standing_topic("flywheel").unwrap();
        let top = say(&store, Some(standing), "On t-47");
        assert_eq!(naming(47), [standing]);
        store.place_topic(top, None, OWNER).unwrap();
        assert_eq!(naming(47), [top]);
        // The migration, run on the posts already stored, finds the same.
        store
            .conn
            .execute_batch(
                "DROP TABLE post_names;
                 DELETE FROM migrations WHERE name LIKE '%_post_names';",
            )
            .unwrap();
        store.migrate_with(crate::store::MIGRATIONS).unwrap();
        assert_eq!((naming(45), naming(46)), (all, vec![]));
        assert_eq!(naming(47), [top]);
    }
}
