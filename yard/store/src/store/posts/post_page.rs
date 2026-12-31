//! The filled page a role's post carries, kept apart from the post
//! (`docs/design/pages.md`, "A page on a post"): who may post one, its row,
//! and the reads of it. The page is checked, filled and drawn as text by the
//! service before the store gets it.

use super::super::{Post, PostKind, Store, StoreError};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use std::collections::BTreeMap;

/// The largest filled page a post keeps, as JSON.
pub const FILLED_PAGE_BYTES: usize = 512 * 1024;

/// A filled page ready to be kept: JSON v1, and its plain form.
#[derive(Debug, Clone)]
pub struct FilledPage {
    pub json: Value,
    pub text: String,
}

fn refusal(why: impl std::fmt::Display) -> StoreError {
    StoreError::Board(format!("--page: {why}"))
}

impl Store {
    /// Refuse a page on a `kind` of post from `sender`, unless a configured
    /// role writes a message or a question with no lane's token.
    pub fn may_post_page(&self, sender: &str, kind: PostKind) -> Result<(), StoreError> {
        if self
            .caller
            .as_deref()
            .is_some_and(|caller| caller.starts_with("lane:"))
        {
            return Err(refusal("a lane's post takes no page"));
        }
        if !self.routing.roles.iter().any(|role| role == sender) {
            return Err(refusal(format!(
                "only a configured role posts a page, not {sender}"
            )));
        }
        if !matches!(kind, PostKind::Post | PostKind::Question) {
            return Err(refusal(format!(
                "a page goes on a message or a question, not a {}",
                kind.word()
            )));
        }
        Ok(())
    }

    /// `page` with every string in it through the redactor, as a post's
    /// body is.
    pub fn redacted_page(&self, page: Value) -> Result<Value, StoreError> {
        self.redacted_strings(page)
    }

    /// Keep `page` with `post`, just written, in the caller's transaction.
    pub fn put_page(&self, post: &Post, page: &FilledPage) -> Result<(), StoreError> {
        self.may_post_page(&post.sender, post.kind)?;
        let json = page.json.to_string();
        if json.len() > FILLED_PAGE_BYTES {
            return Err(refusal("the filled page exceeds 512 KiB"));
        }
        self.conn.execute(
            "INSERT INTO post_pages (post, page, page_text) VALUES (?1, ?2, ?3)",
            params![post.id, json, page.text],
        )?;
        Ok(())
    }

    /// The filled page on `post`, as it was kept.
    pub fn post_page(&self, post: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT page FROM post_pages WHERE post = ?1",
                [post],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The plain form of the page on each of `posts` that has one.
    pub fn page_texts(&self, posts: &[i64]) -> Result<BTreeMap<i64, String>, StoreError> {
        if posts.is_empty() {
            return Ok(BTreeMap::new());
        }
        let list = posts
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut statement = self.conn.prepare(&format!(
            "SELECT post, page_text FROM post_pages WHERE post IN ({list})"
        ))?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
