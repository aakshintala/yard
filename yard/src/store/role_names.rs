//! Roles' display names (`docs/design/console-api.md`, "Display names"):
//! what `yardd` calls a role in what it writes to the owner. A role's id
//! stays what addresses it; the name is only shown. A sentence already
//! written keeps the name it was written with.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::cards::cap;
use super::{Store, StoreError};

/// The most characters a display name may have.
pub const ROLE_NAME_MAX: usize = 24;
/// The names no role may take: the owner, `yardd` and what addresses more
/// than one.
const RESERVED: [&str; 6] = ["owner", "admin", "yard", "yardd", "you", "all"];

/// The audit action a name set writes.
pub const ROLE_NAME_SET: &str = "role.name_set";
/// The audit action a name cleared writes.
pub const ROLE_NAME_CLEARED: &str = "role.name_cleared";

/// The display names, to word sentences with. The default has none, so it
/// gives every role its id: what a text that a role reads is written with.
#[derive(Debug, Clone, Default)]
pub struct Labels(BTreeMap<String, String>);

impl Labels {
    /// A role's label: its display name, else its id.
    pub fn label<'a>(&'a self, role: &'a str) -> &'a str {
        self.0.get(role).map_or(role, String::as_str)
    }

    /// The label as a sentence starts with it: a display name as the role
    /// wrote it, an id capitalised.
    pub fn start(&self, role: &str) -> String {
        match self.0.get(role) {
            Some(name) => name.clone(),
            None => cap(role),
        }
    }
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
    pub fn role_names(&self) -> Result<BTreeMap<String, String>, StoreError> {
        Ok(self
            .conn
            .prepare("SELECT role, name FROM role_names")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// The labels as they stand now.
    pub fn labels(&self) -> Result<Labels, StoreError> {
        Ok(Labels(self.role_names()?))
    }

    /// Set `role`'s display name to `name`, replacing any it had. `roles`
    /// are the configured roles, whose ids and names `name` may not be,
    /// compared without case. Writes `role.name_set` to the audit.
    pub fn set_role_name(&self, role: &str, name: &str, roles: &[&str]) -> Result<(), StoreError> {
        if let Some(reason) = bad_form(name) {
            return Err(StoreError::Board(reason));
        }
        self.joined(|| {
            if RESERVED.iter().any(|word| word.eq_ignore_ascii_case(name)) {
                return Err(StoreError::Board(format!(
                    "\"{name}\" is reserved: no role may be named owner, admin, yard, yardd, you or all"
                )));
            }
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
    pub fn clear_role_name(&self, role: &str) -> Result<bool, StoreError> {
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
                    "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?1, ?3)",
                    params![role, ROLE_NAME_CLEARED, self.now().0],
                )?;
            }
            Ok(had)
        })
    }
}

#[cfg(test)]
mod tests;
