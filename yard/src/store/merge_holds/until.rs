//! The trigger that clears a merge hold, with no run
//! (`docs/design/move.md`, section 3, Merge holds). It is read and judged as a
//! stop's `--until` (`park_until.rs`), and takes `ci_ended` and `main:` too.
//!
//! Holds: the checks of `yard ticket hold --merge-only --until`, what a hold
//! waits for on GitHub, and the tick that clears a hold or tells its setter
//! the trigger can no longer fire.
//!
//! Edit it for: what a merge hold's `--until` takes, when it clears the hold
//! and what is said when it cannot.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params};

use crate::store::commitments::YARDD;
use crate::store::lessons::{Subject, SubjectKind};
use crate::store::park_until::{Pending, Stands, Until, When};
use crate::store::posts::{OWNER, PostKind};
use crate::store::{NewPost, Store, StoreError, Trigger};
use crate::values::ids::TicketId;

impl Store {
    /// [`Store::set_merge_hold`] that clears itself when `written`, a
    /// one-shot trigger, fires. Refused, with no hold set or replaced: a
    /// repeating form, one that has happened or can no longer happen, one
    /// only the held merge can bring about, and a host `hosts` does not name.
    /// Whether the checks or a main it names have passed already is read
    /// from GitHub before this.
    pub fn set_merge_hold_until(
        &self,
        id: TicketId,
        by: &str,
        why: Option<&str>,
        written: &str,
        hosts: &[String],
    ) -> Result<(), StoreError> {
        let refused = |why: String| {
            StoreError::Board(format!(
                "--until {written} is refused: {why}; no merge hold was set"
            ))
        };
        self.joined(|| {
            let (stored, when) = self.read_until(written, None, &refused)?;
            if let When::Shared(trigger) = &when {
                if let Trigger::Closed(on) | Trigger::Merged(on) | Trigger::Live(on) = trigger
                    && *on == id
                {
                    return Err(refused(format!("it waits for the merge of {id} it holds")));
                }
                // A run that failed must never clear a hold.
                if matches!(trigger, Trigger::RunEnded { .. }) {
                    return Err(refused("only a commitment waits for a run".to_string()));
                }
                if matches!(trigger, Trigger::Released { .. }) {
                    return Err(refused("only a commitment waits for a release".to_string()));
                }
                self.check_fact_trigger(trigger)?;
            }
            let (seq, post) = self.conn.query_row(
                "SELECT (SELECT COALESCE(MAX(seq), 0) FROM events),
                        (SELECT COALESCE(MAX(id), 0) FROM posts)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let row = Pending {
                ticket: id,
                by: by.to_string(),
                until: Until {
                    held: 0,
                    trigger: stored,
                    set_seq: seq,
                    set_post: post,
                    set_at: self.now().0,
                },
                met: false,
                skip_parks: None,
            };
            let hosts: BTreeSet<&str> = hosts.iter().map(String::as_str).collect();
            match self.stands(&row, &when, &hosts)? {
                Stands::Waiting => {}
                Stands::Fired => return Err(refused("it has happened already".to_string())),
                Stands::Never(why) => {
                    return Err(refused(format!("it can no longer happen: {why}")));
                }
            }
            self.write_merge_hold(id, true, by, why, Some(&row.until.trigger))?;
            self.conn.execute(
                "UPDATE merge_holds SET until_trigger = ?2, until_seq = ?3, until_post = ?4
                 WHERE ticket_id = ?1",
                params![id.0, row.until.trigger, seq, post],
            )?;
            Ok(())
        })
    }

    /// The trigger of the ticket's merge hold, and whether it can no longer
    /// fire.
    pub fn merge_hold_until(&self, id: TicketId) -> Result<Option<(String, bool)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT until_trigger, until_never_at IS NOT NULL FROM merge_holds
                 WHERE ticket_id = ?1 AND until_trigger IS NOT NULL",
                [id.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// The triggers merge holds still wait for.
    pub(crate) fn merge_hold_waits(&self) -> Result<Vec<Trigger>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT until_trigger FROM merge_holds
             WHERE until_trigger IS NOT NULL AND until_met_at IS NULL
               AND until_never_at IS NULL
             ORDER BY ticket_id",
        )?;
        let written = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        // The forms only a stop or a hold takes wait for nothing on GitHub.
        Ok(written
            .iter()
            .filter_map(|written| Trigger::parse(written).ok())
            .collect())
    }

    /// Note that `met`, a CI end or a passed main, is met on each merge hold
    /// that waits for it, however its trigger is written.
    pub(crate) fn meet_merge_holds(&self, met: &Trigger) -> Result<(), StoreError> {
        // One transaction, so a hold replaced meanwhile is not marked.
        self.joined(|| {
            let mut statement = self.conn.prepare(
                "SELECT ticket_id, until_trigger FROM merge_holds
                 WHERE until_trigger IS NOT NULL AND until_met_at IS NULL",
            )?;
            let waiting = statement
                .query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?
                .collect::<Result<Vec<(i64, String)>, _>>()?;
            for (ticket, written) in waiting {
                if Trigger::parse(&written).ok().as_ref() == Some(met) {
                    self.conn.execute(
                        "UPDATE merge_holds SET until_met_at = ?2 WHERE ticket_id = ?1",
                        params![ticket, self.now().0],
                    )?;
                }
            }
            Ok(())
        })
    }

    /// Clear each merge hold whose trigger has fired, and tell the setter of
    /// each whose trigger can no longer fire. The dispatcher calls it on each
    /// tick, with the names of the configured hosts.
    pub fn settle_merge_holds(&self, hosts: &[String]) -> Result<(), StoreError> {
        let hosts: BTreeSet<&str> = hosts.iter().map(String::as_str).collect();
        for ticket in self.merge_holds_to_settle()? {
            self.settle_merge_hold(ticket, &hosts)?;
        }
        Ok(())
    }

    /// The tickets whose merge hold has a trigger to judge. Only the tickets:
    /// a role can replace or clear a hold before it is settled, so its row is
    /// read when it is.
    fn merge_holds_to_settle(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT ticket_id FROM merge_holds
             WHERE until_trigger IS NOT NULL AND until_never_at IS NULL ORDER BY ticket_id",
        )?;
        let tickets = statement
            .query_map([], |row| Ok(TicketId(row.get(0)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(tickets)
    }

    /// Judge the hold the ticket has now, if it still waits for a trigger,
    /// in the transaction that acts on it.
    fn settle_merge_hold(
        &self,
        ticket: TicketId,
        hosts: &BTreeSet<&str>,
    ) -> Result<(), StoreError> {
        self.joined(|| match self.pending_merge_hold(ticket)? {
            Some(row) => self.settle_pending(&row, hosts),
            None => Ok(()),
        })
    }

    fn pending_merge_hold(&self, ticket: TicketId) -> Result<Option<Pending>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT by, until_trigger, until_seq, until_post, since,
                        until_met_at IS NOT NULL
                 FROM merge_holds
                 WHERE ticket_id = ?1 AND until_trigger IS NOT NULL
                   AND until_never_at IS NULL",
                [ticket.0],
                |row| {
                    Ok(Pending {
                        ticket,
                        by: row.get(0)?,
                        until: Until {
                            held: 0,
                            trigger: row.get(1)?,
                            set_seq: row.get(2)?,
                            set_post: row.get(3)?,
                            set_at: row.get(4)?,
                        },
                        met: row.get(5)?,
                        skip_parks: None,
                    })
                },
            )
            .optional()?)
    }

    fn settle_pending(&self, row: &Pending, hosts: &BTreeSet<&str>) -> Result<(), StoreError> {
        let (ticket, trigger) = (row.ticket, &row.until.trigger);
        let when = When::parse(trigger)?;
        let why = match self.stands(row, &when, hosts)? {
            Stands::Waiting => return Ok(()),
            Stands::Fired => {
                self.write_merge_hold(ticket, false, YARDD, None, Some(trigger))?;
                return Ok(());
            }
            Stands::Never(why) => why,
        };
        self.conn.execute(
            "UPDATE merge_holds SET until_never_at = ?2 WHERE ticket_id = ?1",
            params![ticket.0, self.now().0],
        )?;
        if row.by == OWNER || (!self.is_role(&row.by) && self.role_was_removed(&row.by)?) {
            return Ok(());
        }
        let post = self.new_post_headed(
            &NewPost {
                sender: YARDD.to_string(),
                addressee: Some(row.by.clone()),
                kind: PostKind::Post,
                ticket: Some(ticket),
                reply_to: None,
                body: format!(
                    "{ticket}'s merge hold, set by {}, was to clear when {trigger}, but it can \
                     no longer fire: {why}. The hold stays until `yard ticket hold {ticket} \
                     --merge-only --clear`.",
                    row.by
                ),
            },
            &[],
            &format!("{ticket} stays merge-held: its --until did not clear it"),
        )?;
        // No post of yardd's starts its addressee, so the run is queued here.
        if self.activating(&row.by).is_some() {
            self.queue_activation(
                &row.by,
                Subject::of(SubjectKind::Post, Some(post.id)),
                Some(ticket),
                false,
                YARDD,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TICKET_MERGE_HOLD;
    use crate::store::testing::{store, ticket};

    #[test]
    fn removed_setter_does_not_block_later_merge_holds() {
        let (store, _) = store();
        let first = ticket(&store, "first", &[]).id;
        let later = ticket(&store, "later", &[]).id;
        let watched = ticket(&store, "watched", &[]).id;
        let hosts = ["a".to_string()];
        store
            .set_merge_hold_until(
                first,
                "removed-role",
                Some("wait"),
                &format!("ticket:{watched}:merged"),
                &hosts,
            )
            .unwrap();
        store
            .set_merge_hold_until(later, "surveyor", Some("wait"), "host:a:free", &hosts)
            .unwrap();
        store
            .record_role_removed("removed-role", "owner", &[], &[])
            .unwrap();
        store.close_ticket(watched).unwrap();
        store.fire_host_free("a").unwrap();
        store.settle_merge_holds(&hosts).unwrap();
        store.settle_merge_holds(&hosts).unwrap();
        assert!(store.merge_hold_until(first).unwrap().unwrap().1);
        assert!(store.merge_hold(later).unwrap().is_none());
    }

    /// A role acts on the hold after the tick listed it and before the tick
    /// settles it: what it left is judged, not what was listed.
    #[test]
    fn a_hold_replaced_or_cleared_during_the_tick_is_not_settled_by_its_old_trigger() {
        let (store, _clock) = store();
        let hosts = ["a".to_string(), "b".to_string()];
        let named: BTreeSet<&str> = ["a", "b"].into();
        // One old trigger has fired by the tick, the other can never fire.
        let never = ticket(&store, "never", &[]).id;
        let next = "host:b:free".to_string();
        let mut held = Vec::new();
        for old in ["host:a:free".to_string(), format!("ticket:{never}:merged")] {
            for act in ["until", "plain", "clear"] {
                let id = ticket(&store, act, &[]).id;
                store
                    .set_merge_hold_until(id, "flywheel", Some("old"), &old, &hosts)
                    .unwrap();
                held.push((id, act));
            }
        }
        store.fire_host_free("a").unwrap();
        store.close_ticket(never).unwrap();

        let listed = store.merge_holds_to_settle().unwrap();
        assert_eq!(listed, held.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        for (id, act) in &held {
            match *act {
                "until" => store
                    .set_merge_hold_until(*id, "surveyor", Some("new"), &next, &hosts)
                    .unwrap(),
                "plain" => {
                    store
                        .set_merge_hold(*id, true, "surveyor", Some("new"))
                        .unwrap();
                }
                _ => {
                    store.set_merge_hold(*id, false, "surveyor", None).unwrap();
                }
            }
        }
        let posts = || -> i64 {
            store
                .conn
                .query_row("SELECT COUNT(*) FROM posts", [], |row| row.get(0))
                .unwrap()
        };
        let before = posts();
        for id in listed {
            store.settle_merge_hold(id, &named).unwrap();
        }

        assert_eq!(posts(), before);
        for (id, act) in &held {
            let by = store.merge_hold(*id).unwrap().map(|hold| hold.by);
            let until = store.merge_hold_until(*id).unwrap();
            match *act {
                "until" => assert_eq!(until, Some((next.clone(), false))),
                _ => assert_eq!(until, None),
            }
            assert_eq!(by.is_some(), *act != "clear", "{id} {act}");
            let events = store.events(*id).unwrap();
            let last = events
                .iter()
                .rfind(|event| event.name == TICKET_MERGE_HOLD)
                .unwrap();
            assert_eq!(last.payload["by"], "surveyor", "{id} {act}");
        }

        // The new trigger still clears the hold that names it.
        store.fire_host_free("b").unwrap();
        store.settle_merge_holds(&hosts).unwrap();
        for (id, act) in &held {
            assert_eq!(store.merge_hold(*id).unwrap().is_some(), *act == "plain");
        }
    }
}
