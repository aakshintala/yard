//! Reactions on posts (`docs/design/console-api.md`, Amendment 2026-12-08
//! (22), "Reactions", ticket 64, D-448-1).
//!
//! A reaction is one row per post, reactor and emoji. Anyone in the thread
//! reacts: a member, or the owner, whose reaction does not make it one. A
//! reaction to a configured role's post by anyone else opens a window of
//! [`WINDOW_MS`] on that post; yardd's tick ([`Store::send_reactions`])
//! sends the author one item for it once the window has passed, if any of
//! the reactions made in it is still there. The item is a `report` from
//! `yardd` to the author that replies to the post, outside every topic. It
//! wakes the author only when the post still waits for an answer as the item
//! is sent: an open question, or a decision to be ratified or confirmed.
//! Otherwise it starts nothing, and the author's next brief lists it
//! (roles.md section 3, "For your information"; t-1794). A reaction to the
//! owner's post sends nothing: it marks the thread unread instead (see the
//! console's thread reads).
//!
//! Holds: Reactions on posts: what one emoji is, who may react, the reactions a
//! read draws, the 5-second window and the item it sends the author.
//!
//! Edit it for: `yard react` and the console's reaction writes
//! (`docs/design/console-api.md`, Amendment 22, Reactions).

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use unicode_segmentation::UnicodeSegmentation;

use super::commitments::YARDD;
use super::{
    DecisionStanding, OWNER, Post, PostKind, Store, StoreError, Subject, SubjectKind, Wake,
};

/// How long after the first reaction to a post its author's item is sent.
pub const WINDOW_MS: i64 = 5_000;

/// yard's own agreement, drawn as a "+1" chip.
pub const AGREE: &str = "+1";

/// The refusal of anything but one emoji or `+1`, the same words from the
/// CLI and the console.
pub const NOT_ONE_EMOJI: &str = "a reaction is one emoji, or +1";

/// The most bytes one emoji may take.
const EMOJI_MAX_BYTES: usize = 32;

/// One emoji on a post and who reacted with it, in the order they did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReactionGroup {
    pub emoji: String,
    pub by: Vec<String>,
}

/// Whether `emoji` is a reaction yard takes: `+1`, or exactly one extended
/// grapheme cluster of at most 32 bytes whose first scalar is U+00A9 or
/// above and neither alphabetic nor numeric (D-448-1, answer 4).
pub fn check_emoji(emoji: &str) -> Result<(), StoreError> {
    if emoji == AGREE {
        return Ok(());
    }
    let mut clusters = emoji.graphemes(true);
    let one = clusters.next().is_some() && clusters.next().is_none();
    let first = emoji.chars().next();
    let emoji_like = first.is_some_and(|c| c >= '\u{a9}' && !c.is_alphanumeric());
    match one && emoji_like && emoji.len() <= EMOJI_MAX_BYTES {
        true => Ok(()),
        false => Err(StoreError::Board(NOT_ONE_EMOJI.to_string())),
    }
}

/// The item's words: "<Name> reacted <emoji> to your post <id>: <line>",
/// with several reactors in the order they first reacted, each with its
/// emojis in order, joined by ", " and a final " and ".
fn item_text(reactors: &[(String, Vec<String>)], post: &Post) -> String {
    let said: Vec<String> = reactors
        .iter()
        .map(|(name, emojis)| format!("{name} reacted {}", emojis.join(" ")))
        .collect();
    let who = match said.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => said.concat(),
    };
    format!("{who} to your post {}: {}", post.id, post.headline())
}

impl Store {
    /// React to post `post` as `by` with `emoji`. The post must be in a
    /// thread, `by` a configured role or the owner; a closed thread takes it
    /// and stays closed. Reacting twice with the same emoji does nothing.
    pub fn react(&self, post: i64, by: &str, emoji: &str) -> Result<(), StoreError> {
        check_emoji(emoji)?;
        let tx = self.join()?;
        let target = self.post(post)?;
        let root = self.topic_root(post)?;
        if by != OWNER && !self.routing.roles.iter().any(|role| role == by) {
            return Err(StoreError::NotAParty {
                name: by.to_string(),
                topic: root.id,
            });
        }
        // A window that has run out is settled as it stood at its deadline
        // before this reaction joins the post's reactions, so the reaction
        // opens the next window and is not in the item sent for this one.
        self.settle_expired(post)?;
        let at = self.now();
        let added = self.conn.execute(
            "INSERT OR IGNORE INTO reactions (post_id, \"by\", emoji, at) VALUES (?1, ?2, ?3, ?4)",
            params![post, by, emoji, at.0],
        )?;
        // Only another's reaction to a configured role's post is delivered
        // (D-448-1, answer 5); the window opens at the first and does not
        // restart.
        if added > 0 && by != target.sender && self.routing.roles.contains(&target.sender) {
            self.conn.execute(
                "INSERT OR IGNORE INTO reaction_windows (post_id, opened_at) VALUES (?1, ?2)",
                params![post, at.0],
            )?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// Take back `by`'s reaction `emoji` on post `post`; one that is not
    /// there does nothing. Held to the same rules as [`Store::react`].
    pub fn unreact(&self, post: i64, by: &str, emoji: &str) -> Result<(), StoreError> {
        check_emoji(emoji)?;
        let root = self.topic_root(post)?;
        if by != OWNER && !self.routing.roles.iter().any(|role| role == by) {
            return Err(StoreError::NotAParty {
                name: by.to_string(),
                topic: root.id,
            });
        }
        let tx = self.join()?;
        // Taken back after its window ran out, a reaction still counts in
        // the item that window sends.
        self.settle_expired(post)?;
        self.conn.execute(
            "DELETE FROM reactions WHERE post_id = ?1 AND \"by\" = ?2 AND emoji = ?3",
            params![post, by, emoji],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(())
    }

    /// The reactions on each of `posts` that has any: each emoji in the
    /// order it was first used, with its reactors in the order they reacted.
    pub fn reactions_on(
        &self,
        posts: &[i64],
    ) -> Result<HashMap<i64, Vec<ReactionGroup>>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT \"by\", emoji, at FROM reactions WHERE post_id = ?1 ORDER BY at, rowid",
        )?;
        let mut out = HashMap::new();
        for &post in posts {
            let rows = statement
                .query_map([post], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut groups: Vec<ReactionGroup> = Vec::new();
            for (by, emoji) in rows {
                match groups.iter_mut().find(|group| group.emoji == emoji) {
                    Some(group) => group.by.push(by),
                    None => groups.push(ReactionGroup {
                        emoji,
                        by: vec![by],
                    }),
                }
            }
            if !groups.is_empty() {
                out.insert(post, groups);
            }
        }
        Ok(out)
    }

    /// When anyone but the owner last reacted to a post the owner wrote in
    /// the topic of root `root`; `None` when nobody has. The thread reads
    /// compare it with the owner's last look (D-448-1, answer 1).
    pub fn reacted_to_owner_at(&self, root: i64) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT MAX(r.at) FROM reactions r JOIN posts p ON p.id = r.post_id
             WHERE (p.id = ?1 OR p.topic = ?1) AND p.sender = ?2 AND r.\"by\" <> ?2",
            params![root, OWNER],
            |row| row.get(0),
        )?)
    }

    /// Send each item whose window has passed: one `report` from `yardd`
    /// to the post's author naming the reactions made in the window that
    /// are still there, and wake the author; nothing when none is. yardd's
    /// tick calls it. Returns the items written.
    pub fn send_reactions(&self) -> Result<Vec<Post>, StoreError> {
        let now = self.now().0;
        let due: Vec<(i64, i64)> = self
            .conn
            .prepare(
                "SELECT post_id, opened_at FROM reaction_windows
                 WHERE opened_at + ?1 <= ?2 ORDER BY opened_at, post_id",
            )?
            .query_map(params![WINDOW_MS, now], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut sent = Vec::new();
        for (post_id, opened_at) in due {
            sent.extend(self.deliver_window(post_id, opened_at)?);
        }
        Ok(sent)
    }

    /// Deliver the window of `post` if it has run out: a reaction or a
    /// removal made after the deadline and before the tick must not change
    /// what the window sends.
    fn settle_expired(&self, post: i64) -> Result<(), StoreError> {
        let opened: Option<i64> = self
            .conn
            .query_row(
                "SELECT opened_at FROM reaction_windows
                 WHERE post_id = ?1 AND opened_at + ?2 <= ?3",
                params![post, WINDOW_MS, self.now().0],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(opened_at) = opened {
            self.deliver_window(post, opened_at)?;
        }
        Ok(())
    }

    /// Close the window of `post_id`, opened at `opened_at`, and send its
    /// item: the reactions made from the opening up to, not including, the
    /// deadline, by anyone but the author, that are still there. A post
    /// whose author is no longer a configured role gets none. The item wakes
    /// the author only when [`Store::awaits_answer`] holds for the post now;
    /// any other is left to its next brief, and is not offered to its
    /// `wake_on` or its commitments (D-1794-1).
    fn deliver_window(&self, post_id: i64, opened_at: i64) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        self.conn
            .execute("DELETE FROM reaction_windows WHERE post_id = ?1", [post_id])?;
        let post = self.post(post_id)?;
        let mut item = None;
        if self.is_role(&post.sender) {
            let rows: Vec<(String, String)> = self
                .conn
                .prepare(
                    "SELECT \"by\", emoji FROM reactions
                     WHERE post_id = ?1 AND \"by\" <> ?2 AND at >= ?3 AND at < ?4
                     ORDER BY at, rowid",
                )?
                .query_map(
                    params![post_id, post.sender, opened_at, opened_at + WINDOW_MS],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?
                .collect::<Result<_, _>>()?;
            let mut reactors: Vec<(String, Vec<String>)> = Vec::new();
            for (by, emoji) in rows {
                match reactors.iter_mut().find(|(name, _)| *name == by) {
                    Some((_, emojis)) => emojis.push(emoji),
                    None => reactors.push((by, vec![emoji])),
                }
            }
            if !reactors.is_empty() {
                // In no thread, and marked as it is stored: the owner sees
                // the reaction on the post itself (D-1512-1).
                let sent = self.insert_post(Post {
                    fyi: Vec::new(),
                    id: 0,
                    at: self.now(),
                    sender: YARDD.to_string(),
                    addressee: post.sender.clone(),
                    kind: PostKind::Post,
                    ticket: post.ticket,
                    reply_to: Some(post.id),
                    body: item_text(&reactors, &post),
                    topic: None,
                    tags: Vec::new(),
                    decision: None,
                    detail: None,
                    card: None,
                    card_text: None,
                    card_answer: None,
                    turn: true,
                    revision: 1,
                    edited: false,
                })?;
                if self.awaits_answer(&post)? {
                    self.fire_on_post(&sent)?;
                    // A role with no daily budget is started only by the owner
                    // (roles.md section 3): here, by the owner's reaction.
                    let owner_reacted = reactors.iter().any(|(name, _)| name == OWNER);
                    let startable = self.routing.activating.contains_key(&post.sender)
                        && (owner_reacted || !self.routing.unbudgeted.contains(&post.sender));
                    if startable {
                        // The wake a `wake_on` match of this report queues, so
                        // a role with `post:post` has one activation, not two;
                        // it settles on a clean exit with no reply, as nothing
                        // replies to a reaction.
                        let wake = Subject {
                            kind: SubjectKind::Due,
                            id: Some(sent.id),
                            wake: Some(Wake::Post),
                        };
                        self.queue_activation(&post.sender, wake, sent.ticket, false, YARDD)?;
                    }
                } else {
                    self.record_fyi_unstarted(sent.id, &post.sender)?;
                }
                item = Some(sent);
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(item)
    }

    /// Whether `post` still waits for an answer, so a reaction to it is one
    /// its author acts on: a question with no answer in an open thread, a
    /// major decision not yet ratified, objected to or replaced, or the post
    /// that opened the topic of an owner answer the owner has still to
    /// confirm (D-1794-1). A plain post asks nothing, whatever it says.
    fn awaits_answer(&self, post: &Post) -> Result<bool, StoreError> {
        Ok(match post.kind {
            PostKind::Question => self.topic(post.id)?.awaits_answer(post),
            PostKind::Decision => {
                matches!(self.decision_standing(post)?, DecisionStanding::Awaiting(_))
            }
            PostKind::Post => self.opens_pending_answer(post)?,
            _ => false,
        })
    }
}

#[cfg(test)]
mod tests;
