//! What the store keeps of a ticket's `host:<name>` labels
//! (`docs/design/identities.md`, section 3): who set each, the labels a mark
//! was already set or cleared over, and why they did not mark the ticket.
//!
//! Edit it for: what is recorded of a host label, and which host a ticket's
//! labels ask for. The mark itself is set by `dispatcher/host_label.rs`.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::tickets::TicketState;
use super::{OWNER, Store, StoreError, Ticket};
use crate::values::ids::TicketId;

/// The setter of a label the import or the poll carried from its issue.
const CARRIED_BY_IMPORT: &str = "import";

/// The host `label` names, if it is a `host:<name>` label.
fn labelled_host(label: &str) -> Option<&str> {
    label.strip_prefix("host:").filter(|name| !name.is_empty())
}

/// What is recorded of one ticket's host labels.
#[derive(Debug, Default)]
pub(crate) struct HostLabels {
    /// Each label's setter; a label with none is one yard cannot vouch for.
    pub by: BTreeMap<String, String>,
    /// The host labels, joined, when a mark was last set or cleared.
    pub done: Option<String>,
    pub why: Option<String>,
}

/// An open, unmarked ticket whose host labels have yet to be acted on.
pub(crate) struct HostAsk {
    pub ticket: Ticket,
    /// The host to mark it for, or why its labels ask for none.
    pub host: Result<String, String>,
}

/// The host labels of `labels`, joined: what `done` compares.
fn host_key(labels: &[String]) -> Option<String> {
    let mut hosts: Vec<&str> = labels
        .iter()
        .map(String::as_str)
        .filter(|label| labelled_host(label).is_some())
        .collect();
    hosts.sort_unstable();
    (!hosts.is_empty()).then(|| hosts.join(" "))
}

impl Store {
    pub(crate) fn host_labels(&self, id: TicketId) -> Result<HostLabels, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT by_whom, done, why FROM host_labels WHERE ticket = ?1",
                [id.0],
                |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((by, done, why)) = row else {
            return Ok(HostLabels::default());
        };
        Ok(HostLabels {
            by: serde_json::from_str(&by)?,
            done,
            why,
        })
    }

    /// What each open ticket's host labels ask for. `role` says whether a
    /// setter's name is a role of the config.
    pub(crate) fn host_asks(
        &self,
        role: impl Fn(&str) -> bool,
    ) -> Result<Vec<HostAsk>, StoreError> {
        let mut asks = Vec::new();
        for ticket in self.open_tickets()? {
            asks.extend(self.host_ask(ticket, &role)?);
        }
        Ok(asks)
    }

    /// Run `act` on what ticket `id` asks for now, in one write transaction,
    /// so no mark, clear or label change lands between the read and the
    /// write; an ask that no longer stands is left alone. `act` returns why
    /// the ticket stays unmarked, which is kept on the ticket. An error rolls
    /// back all of it.
    pub(crate) fn answer_host_ask(
        &self,
        id: TicketId,
        role: impl Fn(&str) -> bool,
        act: impl FnOnce(HostAsk) -> Result<Option<String>, StoreError>,
    ) -> Result<(), StoreError> {
        self.atomically(|| {
            let ticket = self.ticket(id)?;
            if ticket.state == TicketState::Closed {
                return Ok(());
            }
            let Some(ask) = self.host_ask(ticket, &role)? else {
                return Ok(());
            };
            // A mark that was set has already cleared what the ticket said.
            if let Some(why) = act(ask)?
                && self.host_labels(id)?.why.as_ref() != Some(&why)
            {
                self.set_host_label_why(id, Some(&why))?;
            }
            Ok(())
        })
    }

    /// What `ticket`'s host labels ask for, if it is unmarked and they have
    /// yet to be acted on.
    fn host_ask(
        &self,
        ticket: Ticket,
        role: &impl Fn(&str) -> bool,
    ) -> Result<Option<HostAsk>, StoreError> {
        let Some(key) = host_key(&ticket.labels) else {
            return Ok(None);
        };
        if ticket.host_mark.is_some() {
            return Ok(None);
        }
        let record = self.host_labels(ticket.id)?;
        if record.done.as_ref() == Some(&key) {
            return Ok(None);
        }
        let hosts: Vec<(&String, &str)> = ticket
            .labels
            .iter()
            .filter_map(|label| Some((label, labelled_host(label)?)))
            .collect();
        let host = match hosts[..] {
            [(label, host)] => {
                let vouched = record.by.get(label).is_some_and(|by| {
                    by == "admin" || by == OWNER || by == CARRIED_BY_IMPORT || role(by)
                });
                match vouched {
                    true => Ok(host.to_string()),
                    false => Err(format!(
                        "no role, admin or import is recorded as setting {label}; \
                         a role or admin adds it again to mark the ticket"
                    )),
                }
            }
            _ => Err(format!("the ticket has more than one host label: {key}")),
        };
        Ok(Some(HostAsk { ticket, host }))
    }

    /// Record a `label` added or removed. `had` says the ticket carried it
    /// before. A caller with a `:` in its name (a lane, a worker, a bare uid)
    /// or none never replaces the setter of a label already there.
    pub(super) fn record_host_label(
        &self,
        id: TicketId,
        label: &str,
        remove: bool,
        had: bool,
    ) -> Result<(), StoreError> {
        if labelled_host(label).is_none() || (remove && !had) {
            return Ok(());
        }
        let mut by = self.host_labels(id)?.by;
        if remove {
            by.remove(label);
        } else {
            match self.caller.as_deref().filter(|name| !name.contains(':')) {
                Some(name) => by.insert(label.to_string(), name.to_string()),
                None if had => return Ok(()),
                None => by.remove(label),
            };
        }
        self.conn.execute(
            "INSERT INTO host_labels (ticket, by_whom) VALUES (?1, ?2)
             ON CONFLICT (ticket) DO UPDATE SET by_whom = ?2",
            params![id.0, serde_json::to_string(&by)?],
        )?;
        // A changed set of labels is read afresh.
        if remove || !had {
            self.conn.execute(
                "UPDATE host_labels SET done = NULL, why = NULL WHERE ticket = ?1",
                [id.0],
            )?;
        }
        Ok(())
    }

    /// The import carried `labels` onto the ticket from its issue.
    pub(super) fn carry_host_labels(
        &self,
        id: TicketId,
        labels: &[String],
    ) -> Result<(), StoreError> {
        let by: BTreeMap<&str, &str> = labels
            .iter()
            .filter(|label| labelled_host(label).is_some())
            .map(|label| (label.as_str(), CARRIED_BY_IMPORT))
            .collect();
        if by.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO host_labels (ticket, by_whom) VALUES (?1, ?2)",
            params![id.0, serde_json::to_string(&by)?],
        )?;
        Ok(())
    }

    /// A slice takes its parent's labels, and with them who set them and
    /// whether a mark over them was cleared.
    pub(super) fn copy_host_labels(
        &self,
        parent: TicketId,
        slice: TicketId,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO host_labels (ticket, by_whom, done)
             SELECT ?1, by_whom, done FROM host_labels WHERE ticket = ?2",
            [slice.0, parent.0],
        )?;
        Ok(())
    }

    /// A mark was set or cleared: the labels as they stand now are dealt
    /// with, so a cleared mark stays cleared until they change.
    pub(super) fn settle_host_labels(&self, id: TicketId) -> Result<(), StoreError> {
        let done = host_key(&self.ticket(id)?.labels);
        let Some(done) = done else {
            return Ok(());
        };
        self.conn.execute(
            "INSERT INTO host_labels (ticket, done) VALUES (?1, ?2)
             ON CONFLICT (ticket) DO UPDATE SET done = ?2, why = NULL",
            params![id.0, done],
        )?;
        Ok(())
    }

    /// Why the ticket's host labels did not mark it, or `None`.
    pub(crate) fn set_host_label_why(
        &self,
        id: TicketId,
        why: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO host_labels (ticket, why) VALUES (?1, ?2)
             ON CONFLICT (ticket) DO UPDATE SET why = ?2",
            params![id.0, why],
        )?;
        Ok(())
    }
}
