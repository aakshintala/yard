//! Roles' display names (`docs/design/console-api.md`, "Display names"):
//! what `yardd` calls a role in what it writes to the owner. A role's id
//! stays what addresses it; the name is only shown. A sentence already
//! written keeps the name it was written with.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, params};

use super::cards::cap;
use super::commitments::YARDD;
use super::posts::OWNER;
use super::{Store, StoreError};
use crate::values::ids::TicketId;

/// The most characters a display name may have.
pub(crate) const ROLE_NAME_MAX: usize = 24;
/// The names no role may take: the owner, `yardd` and what addresses more
/// than one.
const RESERVED: [&str; 6] = ["owner", "admin", "yard", "yardd", "you", "all"];

/// The audit action a name set writes.
pub(crate) const ROLE_NAME_SET: &str = "role.name_set";
/// The audit action a name cleared writes.
pub(crate) const ROLE_NAME_CLEARED: &str = "role.name_cleared";

/// Around a role's id in a text whose labels are not known yet: a label, a
/// label that starts a sentence, and the end of either. Private-use
/// characters, which no id, name or template holds.
const LABEL_MARK: char = '\u{E000}';
const START_MARK: char = '\u{E001}';
const END_MARK: char = '\u{E002}';

/// The display names, to word sentences with. The default has none, so it
/// gives every role its id: what a text that a role reads is written with.
#[derive(Debug, Clone, Default)]
pub struct Labels {
    names: BTreeMap<String, String>,
    marks: bool,
}

impl Labels {
    /// Labels for a text worded later: each is the role's id between marks,
    /// which [`Labels::word`] replaces when the text is written.
    pub(crate) fn marks() -> Labels {
        Labels {
            names: BTreeMap::new(),
            marks: true,
        }
    }

    /// A role's label: its display name, else its id.
    pub(crate) fn label<'a>(&'a self, role: &'a str) -> Cow<'a, str> {
        match self.marks {
            true => format!("{LABEL_MARK}{role}{END_MARK}").into(),
            false => self.names.get(role).map_or(role, String::as_str).into(),
        }
    }

    /// The label as a sentence starts with it: a display name as the role
    /// wrote it, an id capitalised.
    pub(crate) fn start(&self, role: &str) -> String {
        match self.names.get(role) {
            _ if self.marks => format!("{START_MARK}{role}{END_MARK}"),
            Some(name) => name.clone(),
            None => cap(role),
        }
    }

    /// `text`, built with [`Labels::marks`], with these labels in place of
    /// its marks.
    pub(crate) fn word(&self, text: &str) -> String {
        let mut worded = String::new();
        let mut rest = text;
        while let Some(at) = rest.find([LABEL_MARK, START_MARK]) {
            let marked = &rest[at + LABEL_MARK.len_utf8()..];
            let Some(end) = marked.find(END_MARK) else {
                break;
            };
            worded.push_str(&rest[..at]);
            let role = &marked[..end];
            match rest[at..].starts_with(START_MARK) {
                true => worded.push_str(&self.start(role)),
                false => worded.push_str(&self.label(role)),
            }
            rest = &marked[end + END_MARK.len_utf8()..];
        }
        worded + rest
    }
}

/// Whether `text` holds a role between marks.
pub(super) fn is_marked(text: &str) -> bool {
    text.contains([LABEL_MARK, START_MARK]) && text.contains(END_MARK)
}

/// Why `name` is not a display name by its own characters, if it is not.
fn bad_form(name: &str) -> Option<String> {
    let len = name.chars().count();
    if len == 0 || len > ROLE_NAME_MAX {
        return Some(format!(
            "a name is 1 to {ROLE_NAME_MAX} characters; this one has {len}"
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-')
    {
        return Some("a name holds only ASCII letters, digits, spaces and hyphens".to_string());
    }
    (name.starts_with(' ') || name.ends_with(' '))
        .then(|| "a name has no space at either end".to_string())
}

impl Store {
    /// The display names roles have set, by role id.
    pub(crate) fn role_names(&self) -> Result<BTreeMap<String, String>, StoreError> {
        Ok(self
            .conn
            .prepare("SELECT role, name FROM role_names")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// The retired roles, by id, when `roles` are the configured ones: each
    /// name that has posted, or that still has a picture, a display name or
    /// a picked mark (console-api.md, `GET /api/nav`, `retired`). `owner`,
    /// `admin`, `yardd`, `lane`, a ticket's own sender (`t-<n>`) and a lane
    /// (`lane-t-<n>`, which posted before lanes were refused) are senders
    /// that were never roles.
    pub(crate) fn retired_roles(&self, roles: &[&str]) -> Result<BTreeSet<String>, StoreError> {
        // Exclude only lane senders whose suffix parses as a positive i64
        // ticket id; malformed and overflowing names may still be roles.
        const ROLE_SENDER: &str = "NOT (substr(sender, 1, 7) = 'lane-t-'
            AND substr(sender, 8) <> '' AND substr(sender, 8) NOT GLOB '*[^0-9]*'
            AND length(ltrim(substr(sender, 8), '0')) BETWEEN 1 AND 19
            AND (length(ltrim(substr(sender, 8), '0')) < 19
                 OR ltrim(substr(sender, 8), '0') <= '9223372036854775807'))";
        let sql = format!(
            "WITH RECURSIVE senders (name) AS (
                 SELECT (SELECT sender || '' FROM posts INDEXED BY posts_role_sender
                         WHERE {ROLE_SENDER} ORDER BY sender || '' LIMIT 1)
                 UNION ALL
                 SELECT (SELECT sender || '' FROM posts INDEXED BY posts_role_sender
                         WHERE {ROLE_SENDER} AND sender || '' > senders.name
                         ORDER BY sender || '' LIMIT 1)
                 FROM senders WHERE senders.name IS NOT NULL)
             SELECT name FROM senders WHERE name IS NOT NULL
             UNION SELECT name FROM pictures UNION SELECT role FROM role_names
             UNION SELECT role FROM role_marks"
        );
        let mut statement = self.conn.prepare(&sql)?;
        let mut held: BTreeSet<String> = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        held.retain(|name| {
            let ticket = name.strip_prefix("lane-").unwrap_or(name);
            ![OWNER, "admin", YARDD, "lane"].contains(&name.as_str())
                && ticket.parse::<TicketId>().is_err()
                && !roles.contains(&name.as_str())
        });
        Ok(held)
    }

    /// The labels as they stand now.
    pub(crate) fn labels(&self) -> Result<Labels, StoreError> {
        Ok(Labels {
            names: self.role_names()?,
            marks: false,
        })
    }

    /// `text`, built with [`Labels::marks`], as `yardd` writes it in the
    /// thread of `root`: with the labels as they stand in a card to the
    /// owner, and with ids in a thread that a role reads.
    pub(super) fn worded_for(&self, root: i64, text: &str) -> Result<String, StoreError> {
        if !is_marked(text) {
            return Ok(text.to_string());
        }
        let owners = self.post(root)?.addressee == OWNER
            && (self.subscribers(root)?.iter()).all(|name| name == OWNER || name == YARDD);
        Ok(match owners {
            true => self.labels()?.word(text),
            false => Labels::default().word(text),
        })
    }

    /// Set `role`'s display name to `name`, replacing any it had. `roles`
    /// are the configured roles, whose ids and names `name` may not be,
    /// compared without case. A name kept for a role that is configured no
    /// longer is free to take, and that role loses it, so no two roles ever
    /// hold one name. Writes `role.name_set` to the audit.
    pub(crate) fn set_role_name(
        &self,
        role: &str,
        name: &str,
        roles: &[&str],
    ) -> Result<(), StoreError> {
        if let Some(reason) = bad_form(name) {
            return Err(StoreError::Board(reason));
        }
        self.joined(|| {
            if RESERVED.iter().any(|word| word.eq_ignore_ascii_case(name)) {
                return Err(StoreError::Board(format!(
                    "\"{name}\" is reserved: no role may be named owner, admin, yard, yardd, you or all"
                )));
            }
            // The request may hold the config from before a reload that
            // added a role.
            let reloaded = self.roles_since_reload()?;
            let roles: BTreeSet<&str> = roles
                .iter()
                .copied()
                .chain(reloaded.iter().map(String::as_str))
                .collect();
            let names = self.role_names()?;
            for other in roles.iter().filter(|other| **other != role) {
                if other.eq_ignore_ascii_case(name) {
                    return Err(StoreError::Board(format!(
                        "\"{name}\" is the id of the role {other}"
                    )));
                }
                if names
                    .get(*other)
                    .is_some_and(|taken| taken.eq_ignore_ascii_case(name))
                {
                    return Err(StoreError::Board(format!(
                        "\"{name}\" is the name of the role {other}"
                    )));
                }
            }
            for (gone, _) in names.iter().filter(|(holder, taken)| {
                holder.as_str() != role && taken.eq_ignore_ascii_case(name)
            }) {
                self.drop_role_name(gone, YARDD)?;
            }
            let now = self.now().0;
            self.conn.execute(
                "INSERT INTO role_names (role, name, at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (role) DO UPDATE SET name = excluded.name, at = excluded.at",
                params![role, name, now],
            )?;
            self.conn.execute(
                "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?1, ?3)",
                params![role, ROLE_NAME_SET, now],
            )?;
            Ok(())
        })
    }

    /// Clear `role`'s display name. Returns whether it had one; only then
    /// is `role.name_cleared` written to the audit.
    pub(crate) fn clear_role_name(&self, role: &str) -> Result<bool, StoreError> {
        self.drop_role_name(role, role)
    }

    /// Clear each display name that is the id of another of `roles`, the
    /// configured roles as a start or a reload leaves them: a role added
    /// under an id has it, and `yardd` takes the name from the role that
    /// showed it.
    pub(crate) fn free_role_ids(&self, roles: &[&str]) -> Result<(), StoreError> {
        self.joined(|| {
            for (role, name) in self.role_names()? {
                if roles
                    .iter()
                    .any(|other| *other != role && other.eq_ignore_ascii_case(&name))
                {
                    self.drop_role_name(&role, YARDD)?;
                }
            }
            Ok(())
        })
    }

    /// Clear `role`'s display name as `by`. Returns whether it had one.
    fn drop_role_name(&self, role: &str, by: &str) -> Result<bool, StoreError> {
        self.joined(|| {
            let had = self
                .conn
                .query_row(
                    "DELETE FROM role_names WHERE role = ?1 RETURNING role",
                    [role],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .is_some();
            if had {
                self.conn.execute(
                    "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
                    params![by, ROLE_NAME_CLEARED, role, self.now().0],
                )?;
            }
            Ok(had)
        })
    }
}

#[cfg(test)]
mod tests;
