//! The fix-forward tickets yardd files for a red main (pipeline.md section
//! 5, "A red main files its fix"): each ticket's record keeps the runs it was
//! filed or noted for and the failing names they gave, which is the list a
//! later red run is matched against.

use rusqlite::params;
use serde_json::{Value, json};

use super::{NewTicket, Store, StoreError, TicketState, YARDD};
use crate::values::ids::{Priority, TicketId};

/// On the fix ticket's record: yardd filed it as the fix for its repo's main,
/// red at `commit` in run `run` failing `tests` (`docs/design/pipeline.md`,
/// section 5, "A red main files its fix"). `{commit, run, tests}`. Not a
/// conductor event; it annotates the record.
pub(crate) const MAIN_FIX_FILED: &str = "main_fix.filed";
/// On the fix ticket's record: a later red run of main at `commit` that failed
/// some of the same names was noted on the open fix with a `yard note`.
/// `{commit, run, tests}`, `tests` the names new to its list. Not a conductor
/// event; it annotates the record.
pub(crate) const MAIN_FIX_NOTED: &str = "main_fix.noted";

/// A ticket yardd filed for a red main.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MainFix {
    pub(crate) ticket: TicketId,
    /// Every failing name its filing and its notes gave, each once, in the
    /// order they came.
    pub(crate) tests: Vec<String>,
    /// Open and still marked `fixes_main`: the only kind a red run adds to.
    pub(crate) open: bool,
}

impl Store {
    /// Whether the red run of `repo`'s main named `run` (its head and the
    /// Actions runs and attempts that failed) was filed or noted on some
    /// ticket already.
    pub(crate) fn main_run_filed(&self, repo: &str, run: &str) -> Result<bool, StoreError> {
        let found: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE e.name IN (?1, ?2) AND t.repo = ?3
               AND json_extract(e.payload, '$.run') = ?4",
            params![MAIN_FIX_FILED, MAIN_FIX_NOTED, repo, run],
            |row| row.get(0),
        )?;
        Ok(found > 0)
    }

    /// Every ticket of `repo` yardd filed for a red main, oldest first, with
    /// its list of failing names.
    pub(crate) fn main_fixes(&self, repo: &str) -> Result<Vec<MainFix>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT t.id, t.state, t.fixes_main_at IS NOT NULL, e.payload
             FROM events e JOIN tickets t ON t.id = e.ticket_id
             WHERE e.name IN (?1, ?2) AND t.repo = ?3
             ORDER BY t.id, e.seq",
        )?;
        let rows = statement
            .query_map(params![MAIN_FIX_FILED, MAIN_FIX_NOTED, repo], |row| {
                Ok((
                    TicketId(row.get(0)?),
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let open_word = super::text(&TicketState::Open)?;
        let mut fixes: Vec<MainFix> = Vec::new();
        for (ticket, state, marked, payload) in rows {
            let fix = match fixes.last_mut() {
                Some(fix) if fix.ticket == ticket => fix,
                _ => {
                    fixes.push(MainFix {
                        ticket,
                        tests: Vec::new(),
                        open: state == open_word && marked,
                    });
                    let last = fixes.len() - 1;
                    &mut fixes[last]
                }
            };
            let payload: Value = serde_json::from_str(&payload)?;
            let names = payload["tests"].as_array().into_iter().flatten();
            for name in names.filter_map(Value::as_str) {
                if !fix.tests.iter().any(|known| known == name) {
                    fix.tests.push(name.to_string());
                }
            }
        }
        Ok(fixes)
    }

    /// File `new` for the red run at `commit` (`run`), in one transaction: the
    /// ticket filed by yardd, urgent and marked `fixes_main` with `why`, and
    /// [`MAIN_FIX_FILED`] naming the run and its failing `tests`. `None`,
    /// writing nothing, when the run was filed or noted already.
    pub(crate) fn file_main_fix(
        &self,
        new: &NewTicket,
        commit: &str,
        run: &str,
        tests: &[String],
        why: &str,
    ) -> Result<Option<TicketId>, StoreError> {
        self.joined(|| {
            if self.main_run_filed(&new.repo, run)? {
                return Ok(None);
            }
            let id = self.new_ticket_by(Some(YARDD), new)?.id;
            self.set_priority(id, Priority::Urgent, YARDD, Some(why))?;
            self.set_fixes_main(id, true, YARDD, Some(why))?;
            let payload = json!({ "commit": commit, "run": run, "tests": tests });
            self.append_event(id, MAIN_FIX_FILED, &payload)?;
            Ok(Some(id))
        })
    }

    /// Add the red run at `commit` (`run`) to open fix `ticket`, in one transaction:
    /// `text` as a `yard note` from yardd, and [`MAIN_FIX_NOTED`] naming the
    /// run and the names `added` to the ticket's list. False, writing
    /// nothing, when the run was filed or noted already.
    pub(crate) fn note_main_fix(
        &self,
        ticket: TicketId,
        commit: &str,
        run: &str,
        added: &[String],
        text: &str,
    ) -> Result<bool, StoreError> {
        self.joined(|| {
            let repo = self.ticket(ticket)?.repo;
            if self.main_run_filed(&repo, run)? {
                return Ok(false);
            }
            self.note(ticket, YARDD, text, None)?;
            let payload = json!({ "commit": commit, "run": run, "tests": added });
            self.append_event(ticket, MAIN_FIX_NOTED, &payload)?;
            Ok(true)
        })
    }
}
