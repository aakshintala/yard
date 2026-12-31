//! Entries: long-lived text a role keeps current in place, every version
//! kept (`docs/design/roles.md`, section 2d; t-1204). An entry is named by
//! its scope (`all`, a repo `owner/name` or a role) and a name. Each
//! `set` writes the next version; `end` retires the entry, and a later
//! `set` revives it (D-1204-1). Nothing is ever edited or deleted: the rows
//! of `entry_rows` are the history. An entry is never put in a brief by
//! itself.
//!
//! Holds: The rows of `entry_rows`; the scope and name forms; who may write
//! an entry; set, end, show, list and history.
//!
//! Edit it for: What an entry holds and who writes it
//! (`docs/design/roles.md`, section 2d).

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::{OWNER, Store, StoreError};
use crate::values::ids::Timestamp;

/// The most bytes one version's text may hold.
pub(crate) const ENTRY_TEXT_MAX: usize = 16 * 1024;

/// The most bytes an entry's name may hold.
pub(crate) const ENTRY_NAME_MAX: usize = 64;

/// Where an entry lives: shared by every role, one repo's, or one role's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "name")]
pub(crate) enum EntryScope {
    All,
    /// `owner/name`.
    Repo(String),
    /// A role, by its bare name.
    Role(String),
}

impl EntryScope {
    /// `all`, a repo (`owner/name`, with one `/`) or a role's name.
    pub(crate) fn parse(text: &str) -> Result<EntryScope, String> {
        let bad = |why: &str| {
            Err(format!(
                "`{text}` is not a scope: {why}; write all, a repo as owner/name, or a role"
            ))
        };
        if text.is_empty() || text.chars().any(char::is_whitespace) {
            return bad("it is blank or holds a space");
        }
        if text == "all" {
            return Ok(EntryScope::All);
        }
        match text.split_once('/') {
            Some((owner, name)) if !owner.is_empty() && !name.is_empty() && !name.contains('/') => {
                Ok(EntryScope::Repo(text.to_string()))
            }
            Some(_) => bad("a repo is owner/name"),
            None => Ok(EntryScope::Role(text.to_string())),
        }
    }

    /// The scope as it is written and stored.
    pub(crate) fn word(&self) -> &str {
        match self {
            EntryScope::All => "all",
            EntryScope::Repo(name) | EntryScope::Role(name) => name,
        }
    }
}

/// An entry's name: 1 to [`ENTRY_NAME_MAX`] bytes of lowercase letters,
/// digits and `-`.
pub(crate) fn check_entry_name(name: &str) -> Result<(), StoreError> {
    let fits = !name.is_empty()
        && name.len() <= ENTRY_NAME_MAX
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    match fits {
        true => Ok(()),
        false => Err(StoreError::Entry(format!(
            "`{name}` is not an entry name: 1 to {ENTRY_NAME_MAX} bytes of lowercase letters, digits and -"
        ))),
    }
}

/// Whether `by` may write an entry in `scope`: a repo's role in its repo,
/// a role in its own scope, any role in `all`; the owner and admin, and the
/// `--direct` caller that runs as yardd's uid, anywhere. `repo_role` is the
/// role the config names for the scope's repo, when it is a repo.
pub(crate) fn may_write_entry(scope: &EntryScope, by: &str, repo_role: Option<&str>) -> bool {
    if by == OWNER || by == "admin" || by.starts_with("direct:") {
        return true;
    }
    match scope {
        EntryScope::All => true,
        EntryScope::Repo(_) => repo_role == Some(by),
        EntryScope::Role(role) => role == by,
    }
}

/// What a row of an entry's history is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EntryRowKind {
    /// A version: its number and text.
    Set,
    /// The entry retired, with its why.
    End,
}

/// One row of `entry_rows`: a version, or an end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct EntryRow {
    pub(crate) id: i64,
    pub(crate) scope: String,
    pub(crate) name: String,
    pub(crate) kind: EntryRowKind,
    /// The version number, on a `set` row.
    pub(crate) version: Option<i64>,
    /// The version's text, on a `set` row.
    pub(crate) text: Option<String>,
    pub(crate) by: String,
    pub(crate) why: Option<String>,
    pub(crate) at: Timestamp,
}

/// An entry as `show` and `list` read it: its newest version, and the end
/// that retired it when it is ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Entry {
    pub(crate) scope: String,
    pub(crate) name: String,
    pub(crate) version: i64,
    pub(crate) text: String,
    pub(crate) by: String,
    pub(crate) why: Option<String>,
    pub(crate) at: Timestamp,
    /// The end row, when the entry's newest row is an end.
    pub(crate) ended: Option<EntryRow>,
}

const COLUMNS: &str = "id, scope, name, kind, version, text, by, why, at";

fn row_entry(row: &Row<'_>) -> rusqlite::Result<EntryRow> {
    let kind: String = row.get(3)?;
    Ok(EntryRow {
        id: row.get(0)?,
        scope: row.get(1)?,
        name: row.get(2)?,
        kind: match kind.as_str() {
            "set" => EntryRowKind::Set,
            _ => EntryRowKind::End,
        },
        version: row.get(4)?,
        text: row.get(5)?,
        by: row.get(6)?,
        why: row.get(7)?,
        at: Timestamp(row.get(8)?),
    })
}

impl Store {
    /// Write the next version of the entry `scope`/`name` as `by`, and
    /// revive it when it is ended. `repo_role` is the config's role for the
    /// scope's repo. Refused, writing nothing, when `by` may not write the
    /// scope ([`may_write_entry`]), on a bad name, a blank text or one over
    /// [`ENTRY_TEXT_MAX`] bytes, or a blank `why`.
    pub(crate) fn set_entry(
        &self,
        scope: &EntryScope,
        name: &str,
        by: &str,
        text: &str,
        why: Option<&str>,
        repo_role: Option<&str>,
    ) -> Result<EntryRow, StoreError> {
        self.entry_writer(scope, name, by, repo_role)?;
        if text.trim().is_empty() {
            return Err(StoreError::Entry("the text is blank".to_string()));
        }
        if text.len() > ENTRY_TEXT_MAX {
            return Err(StoreError::Entry(format!(
                "the text is {} bytes; a version holds at most {ENTRY_TEXT_MAX}",
                text.len()
            )));
        }
        if why.is_some_and(|why| why.trim().is_empty()) {
            return Err(StoreError::Entry("the --why is blank".to_string()));
        }
        let text = self.redacted(text)?;
        let why = why.map(|why| self.redacted(why)).transpose()?;
        let tx = self.transaction()?;
        let version: i64 = self.conn.query_row(
            "SELECT coalesce(max(version), 0) + 1 FROM entry_rows WHERE scope = ?1 AND name = ?2",
            params![scope.word(), name],
            |row| row.get(0),
        )?;
        let id: i64 = self.conn.query_row(
            "INSERT INTO entry_rows (scope, name, kind, version, text, by, why, at)
             VALUES (?1, ?2, 'set', ?3, ?4, ?5, ?6, ?7) RETURNING id",
            params![scope.word(), name, version, text, by, why, self.now().0],
            |row| row.get(0),
        )?;
        let row = self.entry_row(id)?;
        tx.commit()?;
        Ok(row)
    }

    /// Retire the live entry `scope`/`name` as `by`, with `why`; its
    /// history stays. Refused, writing nothing, as [`Store::set_entry`] is
    /// for the writer, on a blank `why`, for an entry that never was set,
    /// and for one already ended.
    pub(crate) fn end_entry(
        &self,
        scope: &EntryScope,
        name: &str,
        by: &str,
        why: &str,
        repo_role: Option<&str>,
    ) -> Result<EntryRow, StoreError> {
        self.entry_writer(scope, name, by, repo_role)?;
        if why.trim().is_empty() {
            return Err(StoreError::Entry("the --why is blank".to_string()));
        }
        let why = self.redacted(why)?;
        let tx = self.transaction()?;
        let newest = self
            .newest_entry_row(scope.word(), name)?
            .ok_or_else(|| StoreError::NoEntry(format!("{}/{name}", scope.word())))?;
        if newest.kind == EntryRowKind::End {
            return Err(StoreError::Entry(format!(
                "entry {} {name} is already ended, by {}",
                scope.word(),
                newest.by
            )));
        }
        let id: i64 = self.conn.query_row(
            "INSERT INTO entry_rows (scope, name, kind, by, why, at)
             VALUES (?1, ?2, 'end', ?3, ?4, ?5) RETURNING id",
            params![scope.word(), name, by, why, self.now().0],
            |row| row.get(0),
        )?;
        let row = self.entry_row(id)?;
        tx.commit()?;
        Ok(row)
    }

    /// The checks every write makes before it opens a transaction.
    fn entry_writer(
        &self,
        scope: &EntryScope,
        name: &str,
        by: &str,
        repo_role: Option<&str>,
    ) -> Result<(), StoreError> {
        check_entry_name(name)?;
        if may_write_entry(scope, by, repo_role) {
            return Ok(());
        }
        let who = match scope {
            EntryScope::All => "any role".to_string(),
            EntryScope::Repo(repo) => match repo_role {
                Some(role) => format!("{role}, {repo}'s role,"),
                None => format!("no role ({repo} names none)"),
            },
            EntryScope::Role(role) => format!("only {role}"),
        };
        Err(StoreError::Entry(format!(
            "{by} may not write an entry in {}: {who} or the owner may",
            scope.word()
        )))
    }

    fn entry_row(&self, id: i64) -> Result<EntryRow, StoreError> {
        Ok(self.conn.query_row(
            &format!("SELECT {COLUMNS} FROM entry_rows WHERE id = ?1"),
            [id],
            row_entry,
        )?)
    }

    fn newest_entry_row(&self, scope: &str, name: &str) -> Result<Option<EntryRow>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM entry_rows WHERE scope = ?1 AND name = ?2
                     ORDER BY id DESC LIMIT 1"
                ),
                params![scope, name],
                row_entry,
            )
            .optional()?)
    }

    /// The entry `scope`/`name` at `version`, or at its newest version,
    /// with the end that retired it when it is ended now.
    pub(crate) fn entry(
        &self,
        scope: &EntryScope,
        name: &str,
        version: Option<i64>,
    ) -> Result<Entry, StoreError> {
        let missing = || StoreError::NoEntry(format!("{} {name}", scope.word()));
        let newest = self
            .newest_entry_row(scope.word(), name)?
            .ok_or_else(missing)?;
        let ended = (newest.kind == EntryRowKind::End).then_some(newest);
        let set = self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM entry_rows
                     WHERE scope = ?1 AND name = ?2 AND kind = 'set'
                       AND (?3 IS NULL OR version = ?3)
                     ORDER BY version DESC LIMIT 1"
                ),
                params![scope.word(), name, version],
                row_entry,
            )
            .optional()?
            .ok_or_else(|| match version {
                Some(version) => StoreError::Entry(format!(
                    "entry {} {name} has no version {version}",
                    scope.word()
                )),
                None => missing(),
            })?;
        Ok(Entry {
            scope: set.scope,
            name: set.name,
            version: set.version.unwrap_or_default(),
            text: set.text.unwrap_or_default(),
            by: set.by,
            why: set.why,
            at: set.at,
            ended,
        })
    }

    /// Every entry at its newest version, by scope then name: live ones
    /// only unless `all`, which adds ended ones. `scope` keeps one scope's.
    pub(crate) fn entries(
        &self,
        scope: Option<&EntryScope>,
        all: bool,
    ) -> Result<Vec<Entry>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT scope, name FROM entry_rows
             WHERE ?1 IS NULL OR scope = ?1 ORDER BY scope, name",
        )?;
        let names = statement
            .query_map([scope.map(EntryScope::word)], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut entries = Vec::new();
        for (scope, name) in names {
            let entry = self.entry(
                &EntryScope::parse(&scope).map_err(StoreError::Entry)?,
                &name,
                None,
            )?;
            if all || entry.ended.is_none() {
                entries.push(entry);
            }
        }
        Ok(entries)
    }

    /// Every row of the entry `scope`/`name`, oldest first: each version
    /// and each end between them.
    pub(crate) fn entry_history(
        &self,
        scope: &EntryScope,
        name: &str,
    ) -> Result<Vec<EntryRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM entry_rows WHERE scope = ?1 AND name = ?2 ORDER BY id"
        ))?;
        let rows: Vec<EntryRow> = statement
            .query_map(params![scope.word(), name], row_entry)?
            .collect::<Result<_, _>>()?;
        if rows.is_empty() {
            return Err(StoreError::NoEntry(format!("{} {name}", scope.word())));
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests;
