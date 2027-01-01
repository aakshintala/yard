//! When the Claude sign-in that one machine's roles share was made
//! (`docs/design/role-machines.md`, section 4; t-3458). The sign-in itself is
//! never here.
//!
//! Edit for: what yard keeps of a machine's sign-in, and when it says the
//! year is nearly up.

use rusqlite::{OptionalExtension, params};

use super::cards::Card;
use super::{PostKind, Store, StoreError};
use crate::values::host_names::shown_host;

/// How many days a sign-in made with `claude setup-token` works.
const GOOD_FOR: i64 = 365;
/// How many days before the end the chief is told.
const TOLD_BEFORE: i64 = 30;

/// One machine's shared sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineSignIn {
    /// The day it was made, `YYYY-MM-DD`.
    pub made: String,
    /// How many days ago that was.
    pub days: i64,
}

fn alert_key(host: &str, made: &str) -> String {
    format!("machine-sign-in:{host}:{made}")
}

impl Store {
    /// Record that a role's account on `host` holds a sign-in made on `made`.
    /// The newest day is kept, since an account that missed a replacement
    /// still reports the old one. A day that is no date, or is still to come,
    /// is not kept.
    pub fn saw_machine_sign_in(&self, host: &str, made: &str) -> Result<(), StoreError> {
        let before = self.machine_sign_in(host)?.map(|kept| kept.made);
        if before.as_deref() == Some(made) {
            return Ok(());
        }
        self.atomically(|| {
            // A day's grace: that machine's clock may be a little ahead.
            let newer = self.conn.execute(
                "INSERT INTO machine_sign_ins (host, made) SELECT ?1, ?2
                 WHERE date(?2) IS ?2 AND ?2 <= date(?3 / 1000, 'unixepoch', '+1 day')
                 ON CONFLICT (host) DO UPDATE SET made = excluded.made
                 WHERE excluded.made > made",
                params![host, made, self.now().0],
            )?;
            if let (1, Some(before)) = (newer, &before) {
                let text = format!("A new sign-in was made on {made}.");
                self.resolve_card_for(&alert_key(host, before), &text, true)?;
            }
            Ok(())
        })
    }

    /// The sign-in the roles on `host` share, when one was reported.
    pub fn machine_sign_in(&self, host: &str) -> Result<Option<MachineSignIn>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT made, max(0, CAST(julianday(date(?2 / 1000, 'unixepoch'))
                                          - julianday(made) AS INTEGER))
                 FROM machine_sign_ins WHERE host = ?1",
                params![host, self.now().0],
                |row| {
                    Ok(MachineSignIn {
                        made: row.get(0)?,
                        days: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// Tell `chief`, once for each sign-in, that the one on `host` has 30
    /// days or less of its year left.
    pub fn warn_of_old_sign_in(&self, host: &str, chief: &str) -> Result<(), StoreError> {
        let Some(MachineSignIn { made, days }) = self.machine_sign_in(host)? else {
            return Ok(());
        };
        if days < GOOD_FOR - TOLD_BEFORE {
            return Ok(());
        }
        let ends: String = self.conn.query_row(
            "SELECT date(?1, ?2)",
            params![made, format!("+{GOOD_FOR} days")],
            |row| row.get(0),
        )?;
        let shown = shown_host(host);
        let card = Card {
            first: format!("The Claude sign-in on {shown} ends on {ends}."),
            means: "Every role that uses it there stops starting on Claude Code after that day."
                .to_string(),
            act: vec![format!(
                "The owner makes a new one and gives it to that machine: role-machine.py sign-in {shown}."
            )],
            controls: vec![],
            evidence: vec![format!("It was made on {made} and is good for a year.")],
            detail: None,
            key: None,
        };
        let key = alert_key(host, &made);
        self.card_once_for(PostKind::Alert, chief, None, &key, card, true)?;
        Ok(())
    }
}
