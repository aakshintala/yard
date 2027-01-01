//! Author-only text edits and their append-only history. An edit keeps the
//! post's identity, attachments and delivery state; it never runs post wakes.
//!
//! Edit it for: Revision checks, protected posts and `post.edited` history
//! (console-api.md, Editing; contracts.md, Board).

use super::*;

/// A successful text edit, in `post_events`: `{post, revision,
/// replaced_text, by, at}`. `revision` is the new revision; the replaced
/// text belonged to `revision - 1`. Appended atomically with the edit.
/// Not a ticket event: no conductor, wake or unread state consumes it.
pub const POST_EDITED: &str = "post.edited";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostEdit {
    pub post: i64,
    pub revision: i64,
    pub replaced_text: String,
    pub by: String,
    pub at: Timestamp,
}

/// An earlier text, with its revision and who replaced it, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PostVersion {
    pub revision: i64,
    pub text: String,
    pub by: String,
    pub at: Timestamp,
}

fn refused(code: &'static str, reason: &str) -> StoreError {
    StoreError::PostEdit {
        code,
        reason: reason.to_string(),
    }
}

impl Store {
    /// Replace only the text of an eligible post, authored by `by`, at the
    /// revision the caller read. All checks and history share a write lock.
    pub fn edit_post(&self, id: i64, at: i64, by: &str, text: &str) -> Result<Post, StoreError> {
        self.joined(|| {
            let post = self.post(id)?;
            if post.sender != by {
                return Err(refused("author", "only the post's author may edit it"));
            }
            let ratified = post
                .body
                .lines()
                .next()
                .is_some_and(|line| line.split_whitespace().next() == Some("RATIFIED"));
            if post.sender == "yardd"
                || super::super::outside::outside_question(&post.body)
                || super::super::outside::outside_question(text)
                || super::super::machine_asks::machine_question(&post.body)
                || super::super::machine_asks::machine_question(text)
                || post.kind == PostKind::Decision
                || ratified
                || post.card.is_some()
                || post.card_answer.is_some()
                || (post.sender == OWNER && post.kind == PostKind::Answer)
            {
                return Err(refused(
                    "protected",
                    "this post is protected and cannot be edited",
                ));
            }
            if post.revision != at {
                return Err(StoreError::PostRevision {
                    post: id,
                    revision: post.revision,
                    text: post.body,
                });
            }
            let max = super::super::cards::POST_MAX_BYTES;
            if text.len() > max {
                return Err(refused("size", "a post's text is over 65536 bytes"));
            }
            let text = super::write::without_leading_blank_lines(text);
            let files = self.post_files(&[id])?;
            if text.trim().is_empty() && files.is_empty() {
                return Err(StoreError::BlankPost);
            }
            if post.kind == PostKind::Question {
                QuestionBody::parse_new(text).map_err(StoreError::Board)?;
            }
            if by != OWNER && post.kind == PostKind::Question {
                check_question_title(text).map_err(StoreError::Board)?;
            }
            // Use the same decoded-string redaction as a new post. Compare
            // the stored text, not the unredacted input.
            let body = self.redacted_body(post.kind, text)?;
            if body.len() > max {
                return Err(refused("size", "a post's text is over 65536 bytes"));
            }
            if body == post.body {
                return Err(refused("no_change", "the text has not changed"));
            }
            let edit = PostEdit {
                post: id,
                revision: post.revision + 1,
                replaced_text: post.body,
                by: by.to_string(),
                at: self.now(),
            };
            self.conn.execute(
                "UPDATE posts SET body = ?2, revision = ?3 WHERE id = ?1",
                params![id, body, edit.revision],
            )?;
            self.note_names(id)?;
            self.conn.execute(
                "INSERT INTO post_events (post, name, payload, at) VALUES (?1, ?2, ?3, ?4)",
                params![id, POST_EDITED, serde_json::to_string(&edit)?, edit.at.0],
            )?;
            self.post(id)
        })
    }

    /// Each earlier text, oldest first. Reading history changes no pickup,
    /// seen or unread state, and an unedited post has an empty history.
    pub fn post_history(&self, id: i64) -> Result<Vec<PostVersion>, StoreError> {
        self.post(id)?;
        let mut statement = self.conn.prepare(
            "SELECT payload FROM post_events WHERE post = ?1 AND name = ?2 ORDER BY seq",
        )?;
        let payloads =
            statement.query_map(params![id, POST_EDITED], |row| row.get::<_, String>(0))?;
        payloads
            .map(|payload| {
                let edit: PostEdit = serde_json::from_str(&payload?)?;
                Ok(PostVersion {
                    revision: edit.revision - 1,
                    text: edit.replaced_text,
                    by: edit.by,
                    at: edit.at,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
