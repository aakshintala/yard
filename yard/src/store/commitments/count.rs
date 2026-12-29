//! `count:<n>` commitments: "when this query's number reaches n" (roles.md
//! section 2a). They are registered and listed; no sweep checks them yet.
//!
//! Edit it for: What `yard commitment add --when count:<n>` takes, refuses
//! and stores.

use rusqlite::params;

use super::super::posts::check_sender;
use super::{Commitment, CommitmentState, Store, StoreError, check_budget, check_text, text_of};

/// The most open `count:` commitments a role holds.
const COUNT_MAX: usize = 10;

/// The `n` of `count:<n>`, at least 1.
fn threshold(trigger: &str) -> Result<i64, StoreError> {
    trigger
        .strip_prefix("count:")
        .filter(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| {
            StoreError::Count(format!(
                "\"{trigger}\" is refused: write count:<n>, with n at least 1"
            ))
        })
}

impl Store {
    /// Add a `count:<n>` commitment for `role`, reading `query` once under
    /// the role's query permissions. Refused, writing nothing, on a bad `n`
    /// or text, a query that is refused, fails, runs past its second or does
    /// not return one whole number, the role's limits, and for a one-time
    /// one whose number is already at `n`. A repeating one (`repeat`, which
    /// takes the role's `budget`) already at `n` may fire only after a check
    /// finds it below.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_count_commitment(
        &self,
        role: &str,
        trigger: &str,
        query: &str,
        text: &str,
        cap: u32,
        repeat: bool,
        budget: Option<u64>,
    ) -> Result<Commitment, StoreError> {
        check_sender(role)?;
        let n = threshold(trigger)?;
        check_text(text)?;
        if repeat {
            check_budget(role, budget)?;
        }
        if let Some(why) = self.removed_role(role)? {
            return Err(StoreError::Board(why));
        }
        // Read before the write transaction: the query has its own
        // connection and may take its whole second.
        let count = self.count_as(role, query)?;
        let armed = count < n;
        if !armed && !repeat {
            return Err(StoreError::Count(format!(
                "the number is {count}, already at {n} or more: act now instead"
            )));
        }
        self.joined(|| {
            let held: Vec<String> = self
                .commitments(Some(role), &[CommitmentState::Open])?
                .iter()
                .filter(|commitment| commitment.query.is_some())
                .map(Commitment::name)
                .collect();
            if held.len() >= COUNT_MAX {
                return Err(StoreError::Count(format!(
                    "{role} holds {} count: commitments, the most a role may hold \
                     ({COUNT_MAX}): {}; drop one first",
                    held.len(),
                    held.join(", ")
                )));
            }
            if repeat {
                self.check_repeat_room(role)?;
            }
            self.check_cap(role, cap)?;
            let now = self.now();
            let id = self.conn.query_row(
                "INSERT INTO commitments
                 (role, trigger, text, state, created_at, created_by, repeat, activation,
                  count_query, count_last, count_read_at, count_failures, count_armed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?1, ?6, ?7, ?8, ?9, ?5, 0, ?10) RETURNING id",
                params![
                    role,
                    trigger,
                    text,
                    text_of(CommitmentState::Open)?,
                    now.0,
                    repeat,
                    self.activation_of(role),
                    query,
                    count,
                    armed
                ],
                |row| row.get(0),
            )?;
            self.commitment(id)
        })
    }
}
