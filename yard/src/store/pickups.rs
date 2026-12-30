//! Pick-ups (console-api.md, ticket 23): the first time `yardd` gave a post
//! to a role, by `yard wait`, `yard read` or the brief of the role's job. A
//! later pick-up of the same post by the same role changes nothing. A store
//! opened read-only records none.

use std::collections::HashMap;

use rusqlite::params;

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// A role's pick-up of a post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pickup {
    pub role: String,
    pub(crate) at: Timestamp,
}

impl Store {
    /// Record that `role` picked up each of `posts`, unless it already had;
    /// a post `role` wrote itself is skipped. Only a configured role picks
    /// up: the owner, `all`, `yardd` and a lane record nothing.
    pub(crate) fn pick_up(&self, role: &str, posts: &[i64]) -> Result<(), StoreError> {
        if posts.is_empty() || !self.routing.roles.iter().any(|name| name == role) {
            return Ok(());
        }
        // A store opened read-only (`yard --backup`) records nothing.
        if self.conn.is_readonly(rusqlite::MAIN_DB)? || self.unconfirmed_deploy()?.is_some() {
            return Ok(());
        }
        let tx = self.join()?;
        let now = self.now().0;
        {
            let mut statement = self.conn.prepare(
                "INSERT OR IGNORE INTO post_pickups (post, role, at)
                 SELECT id, ?2, ?3 FROM posts WHERE id = ?1 AND sender <> ?2",
            )?;
            for post in posts {
                statement.execute(params![post, role, now])?;
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// As [`Store::pick_up`], for the caller of the request: a role whose
    /// token made it, activation or not. Nothing when the caller is not
    /// known or is not a role.
    pub(crate) fn pick_up_as_caller(&self, posts: &[i64]) -> Result<(), StoreError> {
        match &self.caller {
            Some(name) => self.pick_up(name, posts),
            None => Ok(()),
        }
    }

    /// As [`Store::pick_up`], for the posts a `--for <role>` read or wait
    /// returned: they reach `role` only when `role` is the caller. A call
    /// whose caller is known to be anyone else (the owner, an admin, a
    /// lane, another role) records nothing.
    pub(crate) fn pick_up_for(&self, role: &str, posts: &[i64]) -> Result<(), StoreError> {
        match &self.caller {
            Some(name) if name != role => Ok(()),
            _ => self.pick_up(role, posts),
        }
    }

    /// As [`Store::pick_up_for`], for the posts a `yard wait --for <role>`
    /// returned: they reach `role` when `role` or admin is the caller. Role
    /// sessions call `yard` as admin until each holds its own token
    /// (console-api.md, "Whether the role has it"), and `wait` is how a
    /// session receives its posts. A wait by another role or a lane records
    /// nothing.
    pub(crate) fn pick_up_for_wait(&self, role: &str, posts: &[i64]) -> Result<(), StoreError> {
        match self.caller.as_deref() {
            Some(name) if name != role && name != "admin" => Ok(()),
            _ => self.pick_up(role, posts),
        }
    }

    /// The pick-ups of every post in the topic of root `root`, by post, each
    /// list oldest first, ties by role.
    pub fn pickups_in(&self, root: i64) -> Result<HashMap<i64, Vec<Pickup>>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT k.post, k.role, k.at FROM post_pickups k JOIN posts p ON p.id = k.post
             WHERE p.id = ?1 OR p.topic = ?1 ORDER BY k.at, k.role",
        )?;
        let rows = statement.query_map([root], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                Pickup {
                    role: row.get(1)?,
                    at: Timestamp(row.get(2)?),
                },
            ))
        })?;
        let mut by_post: HashMap<i64, Vec<Pickup>> = HashMap::new();
        for row in rows {
            let (post, pickup) = row?;
            by_post.entry(post).or_default().push(pickup);
        }
        Ok(by_post)
    }

    /// The pick-ups of each of `posts`, by post and ordered as
    /// [`Store::pickups_in`] gives them, in one query.
    pub fn pickups_of(&self, posts: &[i64]) -> Result<HashMap<i64, Vec<Pickup>>, StoreError> {
        let mut by_post: HashMap<i64, Vec<Pickup>> = HashMap::new();
        if posts.is_empty() {
            return Ok(by_post);
        }
        let list = posts
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut statement = self.conn.prepare(&format!(
            "SELECT post, role, at FROM post_pickups WHERE post IN ({list}) ORDER BY at, role"
        ))?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                Pickup {
                    role: row.get(1)?,
                    at: Timestamp(row.get(2)?),
                },
            ))
        })?;
        for row in rows {
            let (post, pickup) = row?;
            by_post.entry(post).or_default().push(pickup);
        }
        Ok(by_post)
    }

    /// `role`'s pick-ups, oldest first: `(post, at)`.
    #[cfg(test)]
    pub(crate) fn pickups_by(&self, role: &str) -> Result<Vec<(i64, Timestamp)>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT post, at FROM post_pickups WHERE role = ?1 ORDER BY at, post")?;
        let rows = statement.query_map([role], |row| Ok((row.get(0)?, Timestamp(row.get(1)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;
    use crate::store::{NewPost, PostKind};

    #[test]
    fn the_first_pick_up_stands_and_the_readers_own_post_and_names_that_are_no_role_are_skipped() {
        let (store, clock) = store();
        let note = store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "Look.".to_string(),
            })
            .unwrap();
        store.pick_up("flywheel", &[note.id]).unwrap();
        clock.advance(std::time::Duration::from_secs(60));
        store.pick_up("flywheel", &[note.id]).unwrap();
        store.pick_up("owner", &[note.id]).unwrap();
        store.pick_up("lane-a", &[note.id]).unwrap();
        // A role's own post is not its pick-up.
        let own = store
            .new_post(&NewPost {
                sender: "flywheel".to_string(),
                addressee: Some("surveyor".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "Mine.".to_string(),
            })
            .unwrap();
        store.pick_up("flywheel", &[own.id]).unwrap();
        assert!(store.pickups_in(own.id).unwrap().is_empty());
        let pickups = store.pickups_in(note.id).unwrap();
        assert_eq!(
            pickups[&note.id],
            [Pickup {
                role: "flywheel".to_string(),
                at: Timestamp(1_000)
            }]
        );
    }
}
