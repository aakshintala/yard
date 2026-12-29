//! The reports the app makes of a launch that ended badly (console-api.md,
//! "The app's reports"): each is a post from `yardd` to the role `[console]
//! app_reports` names, written once for its id. Edited for how such a report
//! is posted and who reads the owner's reply to it.

use rusqlite::OptionalExtension;

use super::commitments::YARDD;
use super::{NewPost, PostKind, Store, StoreError};

/// The first line of every report's post. It tells the role the words below
/// are the app's, and nobody's message.
pub(crate) const APP_REPORT_HEADLINE: &str = "Automatic report from the app";

impl Store {
    /// The role the app's reports go to, when `[console] app_reports` names
    /// one.
    pub(crate) fn app_reports_role(&self) -> Option<&str> {
        self.routing.app_reports.as_deref()
    }

    /// Posts the report `id` to `role` as a thread of its own, and returns
    /// the thread's root. An id already posted returns that root again and
    /// writes nothing.
    pub(crate) fn post_app_report(
        &self,
        id: &str,
        text: &str,
        role: &str,
    ) -> Result<i64, StoreError> {
        self.joined(|| {
            let taken: Option<i64> = self
                .conn
                .query_row("SELECT post FROM app_reports WHERE id = ?1", [id], |row| {
                    row.get(0)
                })
                .optional()?;
            if let Some(post) = taken {
                return Ok(post);
            }
            let new = NewPost {
                sender: YARDD.to_string(),
                addressee: Some(role.to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: text.to_string(),
            };
            let post = self.new_post_headed(&new, &[], APP_REPORT_HEADLINE)?.id;
            self.conn.execute(
                "INSERT INTO app_reports (id, post) VALUES (?1, ?2)",
                rusqlite::params![id, post],
            )?;
            Ok(post)
        })
    }

    /// Whether the thread whose root is `post` is one of the app's reports.
    pub(super) fn is_app_report(&self, post: i64) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM app_reports WHERE post = ?1", [post], |_| {
                Ok(())
            })
            .optional()?
            .is_some())
    }
}
