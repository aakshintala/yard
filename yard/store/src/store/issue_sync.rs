//! What the issue sync (`docs/design/move.md`, section 5) keeps between
//! ticks: each repo's poll cursor, what its last import left for the next
//! poll, per ticket the text, carried labels and milestone yard last wrote
//! to the ticket's issue, and the marks (`issue_marks`) of the tickets whose
//! issue may differ from that. Triggers set a mark on each change to what is
//! published; a sync takes away only the marks it read.

use std::time::Duration;

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::ids::{IssueNumber, TicketId, Timestamp};

/// A row of `issue_published`: title, body, labels and milestone.
type PublishedRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// A finished import the poll has not yet been through its listing after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueImport {
    /// When it began, before its first GitHub read.
    pub began: Timestamp,
    /// Whether any issue of the repo had a ticket when it began.
    pub had_tickets: bool,
}

/// `at` as GitHub writes an issue's `updated_at`, to the second, so the two
/// compare as text.
pub fn github_time(at: Timestamp) -> String {
    let minute = super::format_at(at);
    let second = at.0.rem_euclid(60_000) / 1_000;
    format!("{}:{second:02}Z", &minute[..minute.len() - 1])
}

/// What yard last wrote to a ticket's issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub title: String,
    pub body: String,
    /// Carried labels, sorted.
    pub labels: Vec<String>,
    pub milestone: Option<String>,
}

/// One change to what a ticket publishes, not yet seen through by a sync. A
/// later change to the same ticket replaces it with a mark of another `id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IssueMark {
    pub id: i64,
    pub ticket: TicketId,
}

impl Store {
    /// The marked tickets of `repo`, in ticket order: every one whose issue
    /// may differ from what yard last wrote. Reads no ticket.
    pub fn issue_marks(&self, repo: &str) -> Result<Vec<IssueMark>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT id, ticket FROM issue_marks WHERE repo = ?1 ORDER BY ticket")?;
        Ok(statement
            .query_map([repo], |row| {
                Ok(IssueMark {
                    id: row.get(0)?,
                    ticket: TicketId(row.get(1)?),
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Mark every linked ticket of `repo`, so the next sync compares them
    /// all.
    pub fn mark_every_issue(&self, repo: &str) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        self.conn
            .execute("DELETE FROM issue_marks WHERE repo = ?1", [repo])?;
        self.conn.execute(
            "INSERT INTO issue_marks (ticket, repo) SELECT id, repo FROM tickets
             WHERE repo = ?1 AND github_issue IS NOT NULL AND NOT internal ORDER BY id",
            [repo],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Take away `marks`, whose tickets need nothing written. A ticket
    /// changed since keeps its newer mark.
    pub fn clear_issue_marks(&self, marks: &[IssueMark]) -> Result<(), StoreError> {
        if marks.is_empty() {
            return Ok(());
        }
        let tx = self.transaction()?;
        {
            let mut statement = self.conn.prepare("DELETE FROM issue_marks WHERE id = ?1")?;
            for mark in marks {
                statement.execute([mark.id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Record `published` as written to the marked ticket's issue and take
    /// its mark away, in one transaction. A ticket changed since the mark
    /// was read stays marked.
    pub fn settle_issue_mark(
        &self,
        mark: IssueMark,
        published: &Published,
    ) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let unchanged = self
            .conn
            .execute("DELETE FROM issue_marks WHERE id = ?1", [mark.id])?
            == 1;
        self.set_published(mark.ticket, published)?;
        if unchanged {
            // The mark that recording it has just set.
            self.conn
                .execute("DELETE FROM issue_marks WHERE ticket = ?1", [mark.ticket.0])?;
        }
        tx.commit()?;
        Ok(())
    }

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

    /// The place the last poll of `repo` got to, under whatever
    /// `only_label`.
    pub fn poll_place(&self, repo: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT since FROM issue_polls WHERE repo = ?1",
                [repo],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Whether any issue of `repo` has a ticket.
    pub fn any_issue_ticketed(&self, repo: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM tickets WHERE repo = ?1 AND github_issue IS NOT NULL)",
            [repo],
            |row| row.get(0),
        )?)
    }

    /// Record an import of `repo` that finished, for the next poll.
    pub fn record_import(
        &self,
        repo: &str,
        import: &IssueImport,
        only_label: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO issue_imports (repo, began, only_label, had_tickets)
             VALUES (?1, ?2, ?3, ?4)",
            params![repo, import.began.0, only_label, import.had_tickets],
        )?;
        Ok(())
    }

    /// The import of `repo` the poll is still to go through its listing
    /// after. One made under another `only_label` is forgotten: the poll
    /// then starts from the first issue.
    pub fn poll_import(
        &self,
        repo: &str,
        only_label: Option<&str>,
    ) -> Result<Option<IssueImport>, StoreError> {
        self.conn.execute(
            "DELETE FROM issue_imports WHERE repo = ?1 AND only_label IS NOT ?2",
            params![repo, only_label],
        )?;
        Ok(self
            .conn
            .query_row(
                "SELECT began, had_tickets FROM issue_imports WHERE repo = ?1",
                [repo],
                |row| {
                    Ok(IssueImport {
                        began: Timestamp(row.get(0)?),
                        had_tickets: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// Forget `import`, the poll having been through its listing. One
    /// recorded since is kept.
    pub fn end_import(&self, repo: &str, import: &IssueImport) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM issue_imports WHERE repo = ?1 AND began = ?2",
            params![repo, import.began.0],
        )?;
        Ok(())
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
        Ok(self
            .kept_stop(ticket)?
            .is_some_and(|stop| stop.reason == "imported"))
    }
}
