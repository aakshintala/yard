//! Indexed topic-page candidates and mark-all-read candidates. Payloads are
//! read only after the page's metadata filters have selected a root.

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::store::YARDD;

    fn check(store: &Store) {
        let mut stmt = store.conn.prepare("SELECT root, last_id, closed_id, read_id FROM topic_last ORDER BY root").unwrap();
        let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, Option<i64>>(2)?, row.get::<_, i64>(3)?))).unwrap();
        for row in rows {
            let (root, last, closed, read) = row.unwrap();
            let topic = store.topic(root).unwrap();
            let newest = topic.replies.iter().rev().find(|post| post.kind != PostKind::Event).unwrap_or(&topic.root).id;
            let settled = topic.replies.iter().rev().find(|post| {
                resolves(post) || (post.kind == PostKind::Answer && !topic.replies.iter().any(|q| q.id == post.reply_to.unwrap_or(0) && q.kind == PostKind::Question))
            }).map(|post| post.id);
            assert_eq!((last, closed, read), (newest, settled, store.read_of(root).unwrap().map_or(0, |(id, _)| id)), "root {root}");
        }
    }

    fn post(store: &Store, kind: PostKind, reply: Option<i64>) -> i64 {
        store.new_post(&NewPost {
            sender: if kind == PostKind::Question { "role" } else { OWNER }.into(),
            addressee: reply.is_none().then(|| if kind == PostKind::Question { OWNER } else { "role" }.into()),
            kind, reply_to: reply, ticket: None, body: "A post".into(),
        }).unwrap().id
    }

    #[test]
    fn page_facts_follow_posts_closes_reopens_moves_and_reads() {
        let (store, _) = crate::store::testing::store();
        let a = post(&store, PostKind::Question, None);
        check(&store);
        let b = post(&store, PostKind::Post, None);
        let reply = post(&store, PostKind::Post, Some(a));
        check(&store);
        store.mark_read(a, reply).unwrap();
        check(&store);
        let answer = post(&store, PostKind::Answer, Some(a));
        check(&store);
        store.conn.execute("UPDATE posts SET kind = 'post' WHERE id = ?1", [answer]).unwrap();
        check(&store);
        store.resolve_topic(a, YARDD, None).unwrap();
        check(&store);
        store.conn.execute("UPDATE posts SET detail = NULL WHERE topic = ?1 AND kind = 'event'", [a]).unwrap();
        check(&store);
        store.conn.execute("UPDATE posts SET topic = ?1 WHERE id = ?2", params![b, reply]).unwrap();
        check(&store);
        store.mark_read(b, reply).unwrap();
        check(&store);
        store.conn.execute("DELETE FROM reads WHERE topic = ?1", [a]).unwrap();
        check(&store);
    }
}
