//! The owner's model and effort pick of a thread, and the models the
//! console shows for one (`docs/design/console-api.md`, "Model picks").
//!
//! Holds: The `thread_picks` table, and the recorded models read for it.
//!
//! Edit it for: What is kept of a pick. What a pick may be and what the
//! console shows are in `service/console/picks.rs`.

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};

impl Store {
    /// The `(model, effort)` pick of the thread of root `root`.
    pub fn thread_pick(&self, root: i64) -> Result<(String, String), StoreError> {
        let pick = self
            .conn
            .query_row(
                "SELECT model, effort FROM thread_picks WHERE root = ?1",
                [root],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(pick.unwrap_or_else(|| ("auto".into(), "auto".into())))
    }

    /// Set the picks given on the thread of root `root`; one left out stays.
    pub fn set_thread_pick(
        &self,
        root: i64,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO thread_picks (root, model, effort)
             VALUES (?1, coalesce(?2, 'auto'), coalesce(?3, 'auto'))
             ON CONFLICT (root) DO UPDATE
                 SET model = coalesce(?2, model), effort = coalesce(?3, effort)",
            params![root, model, effort],
        )?;
        Ok(())
    }

    /// The recorded model of the run that wrote post `id`, when one is
    /// stored.
    pub fn post_model(&self, id: i64) -> Result<Option<String>, StoreError> {
        let model = self
            .conn
            .query_row(
                "SELECT a.model FROM posts p JOIN activations a ON a.id = p.activation
                 WHERE p.id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(model.flatten())
    }

    /// The recorded model of `role`'s latest run in the owner's thread of
    /// `root`, and whether it was a cheaper entry than the role's `model`.
    pub fn latest_thread_model(
        &self,
        role: &str,
        root: i64,
    ) -> Result<Option<(String, bool)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT model, coalesce(wake_model, 0) FROM activations
                 WHERE owner_thread = ?2 AND role = ?1 AND model IS NOT NULL
                 ORDER BY id DESC LIMIT 1",
                params![role, root],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }
}
