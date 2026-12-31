//! A post's page as it was filled when posted: `GET /api/posts/{id}/page` (console-api.md,
//! `board.md`, "A post's page").

use super::page::{self, Page};
use super::{Answer, Fetch, is_sign_in};

/// Why there is no page to draw. Either way the post keeps its plain form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoPage {
    /// No answer, or one that is not a page: another read may bring it.
    Unread,
    /// A page this app cannot draw. A posted page never changes, so it is not read again.
    Unknown,
}

pub(crate) fn get(fetch: &dyn Fetch, origin: &str, post: u64) -> Result<Page, NoPage> {
    match fetch.get(&format!("{origin}/api/posts/{post}/page")) {
        Ok(answer) if is_sign_in(&answer) => Err(NoPage::Unread),
        Ok(Answer { status: 200, body }) => {
            page::check(body.as_bytes()).map_err(|_| NoPage::Unknown)
        }
        _ => Err(NoPage::Unread),
    }
}
