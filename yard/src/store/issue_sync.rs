//! What the issue sync (`docs/design/move.md`, section 5) keeps between
//! ticks: each repo's poll cursor, and per ticket the text, carried labels
//! and milestone yard last wrote to the ticket's issue.

use std::time::Duration;

use rusqlite::{OptionalExtension, params};

use super::parks::{open_stop, stop_reason};
use super::{Store, StoreError};
use crate::types::{IssueNumber, TicketId};

/// A row of `issue_published`: title, body, labels and milestone.
type PublishedRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// What yard last wrote to a ticket's issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub title: String,
    pub body: String,
    /// Carried labels, sorted.
    pub labels: Vec<String>,
    pub milestone: Option<String>,
}

impl Store {
    /// The `updated_at` the next poll of `repo` reads from; `None` before
    /// the first poll, and when the last one ran under another `only_label`:
    /// the issues that fence left out were passed over, so the poll starts
    /// again.
    pub fn poll_since(
        &self,
        repo: &str,
        only_label: Option<&str>,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT since FROM issue_polls WHERE repo = ?1 AND only_label IS ?2",
                params![repo, only_label],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_poll_since(
        &self,
        repo: &str,
        since: &str,
        only_label: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO issue_polls (repo, since, only_label) VALUES (?1, ?2, ?3)
             ON CONFLICT (repo) DO UPDATE SET since = excluded.since,
                 only_label = excluded.only_label",
            params![repo, since, only_label],
        )?;
        Ok(())
    }

    /// Mark `ticket` as holding text from outside the team: GitHub's edit
    /// of its issue was taken in, and the API does not say who made it.
    pub fn mark_outside(&self, ticket: TicketId) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE tickets SET outside = 1 WHERE id = ?1", [ticket.0])?;
        Ok(())
    }

    /// What yard last wrote to `ticket`'s issue; `None` before the first
    /// write, and for a ticket that still wants its issue.
    pub fn published(&self, ticket: TicketId) -> Result<Option<Published>, StoreError> {
        let row: Option<PublishedRow> = self
            .conn
            .query_row(
                "SELECT title, body, labels, milestone FROM issue_published WHERE ticket_id = ?1",
                [ticket.0],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((Some(title), body, labels, milestone)) = row else {
            return Ok(None);
        };
        Ok(Some(Published {
            title,
            body: body.unwrap_or_default(),
            labels: labels
                .and_then(|labels| serde_json::from_str(&labels).ok())
                .unwrap_or_default(),
            milestone,
        }))
    }

    pub fn set_published(&self, ticket: TicketId, published: &Published) -> Result<(), StoreError> {
        let labels = serde_json::to_string(&published.labels).unwrap_or_else(|_| "[]".into());
        self.conn.execute(
            "INSERT INTO issue_published (ticket_id, title, body, labels, milestone)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (ticket_id) DO UPDATE SET title = excluded.title,
                 body = excluded.body, labels = excluded.labels, milestone = excluded.milestone",
            params![
                ticket.0,
                published.title,
                published.body,
                labels,
                published.milestone
            ],
        )?;
        Ok(())
    }

    /// Mark `ticket`, made in yard, as wanting an issue: the next tick files
    /// it.
    pub fn want_issue(&self, ticket: TicketId) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO issue_published (ticket_id) VALUES (?1)",
            [ticket.0],
        )?;
        Ok(())
    }

    /// The tickets of `repo` that want an issue and have none. A ticket
    /// closed before its issue was filed still wants it: the issue is filed
    /// and closed, so GitHub has the record.
    pub fn issues_wanted(&self, repo: &str) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT tickets.id FROM issue_published
             JOIN tickets ON tickets.id = issue_published.ticket_id
             WHERE tickets.repo = ?1 AND issue_published.title IS NULL
               AND tickets.github_issue IS NULL AND NOT tickets.internal
             ORDER BY tickets.id",
        )?;
        Ok(statement
            .query_map([repo], |row| Ok(TicketId(row.get(0)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// Take the claim on filing `ticket`'s issue for `lease`: true for one
    /// caller at a time, in any connection, until the claim runs out or the
    /// issue is recorded. A claim that is not taken is another sync's.
    pub fn claim_filing(&self, ticket: TicketId, lease: Duration) -> Result<bool, StoreError> {
        let now = self.now();
        let claimed = self.conn.execute(
            "UPDATE issue_published SET claimed_until = ?2
             WHERE ticket_id = ?1 AND title IS NULL
               AND (claimed_until IS NULL OR claimed_until <= ?3)",
            params![ticket.0, now.plus(lease).0, now.0],
        )?;
        Ok(claimed == 1)
    }

    /// Give up the claim of [`Store::claim_filing`], so the next sync files.
    pub fn release_filing(&self, ticket: TicketId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE issue_published SET claimed_until = NULL WHERE ticket_id = ?1",
            [ticket.0],
        )?;
        Ok(())
    }

    /// The word written into the issue filed for `ticket`, if a filing was
    /// started.
    pub fn filing(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT filing FROM issue_published WHERE ticket_id = ?1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Keep `word` as the one written into `ticket`'s issue, before the
    /// issue is filed.
    pub fn set_filing(&self, ticket: TicketId, word: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE issue_published SET filing = ?2 WHERE ticket_id = ?1",
            params![ticket.0, word],
        )?;
        Ok(())
    }

    /// The ticket of `repo` that wants an issue and whose filing word is
    /// `word`.
    pub fn wanted_by_filing(&self, repo: &str, word: &str) -> Result<Option<TicketId>, StoreError> {
        for id in self.issues_wanted(repo)? {
            if self.filing(id)?.as_deref() == Some(word) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Record `issue` as `ticket`'s, with what was written to it, in one
    /// transaction.
    pub fn set_issue(
        &self,
        ticket: TicketId,
        issue: IssueNumber,
        published: &Published,
    ) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        self.conn.execute(
            "UPDATE tickets SET github_issue = ?2 WHERE id = ?1",
            params![ticket.0, issue.0],
        )?;
        self.set_published(ticket, published)?;
        tx.commit()?;
        Ok(())
    }

    /// The ticket is parked `imported` and not yet triaged.
    pub fn is_untriaged(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let events = self.events(ticket)?;
        Ok(open_stop(&events).is_some_and(|stop| {
            stop_reason(&events[stop].name, &events[stop].payload).as_deref() == Some("imported")
        }))
    }
}
