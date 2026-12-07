//! `GET /api/nav`: the left column.

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/nav`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<Nav, ReadError> {
    super::read(fetch, &format!("{origin}/api/nav"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Nav {
    pub needs_you: u32,
    pub merged_today: u32,
    pub works: Vec<Work>,
    pub general: Counts,
    pub direct: Vec<Direct>,
    pub system: System,
    /// Each role's mark, for a role with no `direct` row.
    #[serde(default)]
    pub roles: std::collections::BTreeMap<String, Role>,
}

impl Nav {
    /// The mark of `role`, when the nav gives one.
    pub fn mark(&self, role: &str) -> Option<&Mark> {
        self.roles.get(role).map(|r| &r.mark).or_else(|| {
            self.direct
                .iter()
                .find(|d| d.role == role)
                .and_then(|d| d.mark.as_ref())
        })
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Work {
    pub slug: String,
    pub name: String,
    /// `work` or `stream`.
    pub kind: String,
    pub open: u32,
    pub needs_you: u32,
    #[serde(default)]
    pub unread: u32,
    #[serde(default)]
    pub last_at: Option<i64>,
    /// A hidden channel is not listed (Amendment 2026-12-06 (10)).
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Counts {
    pub open: u32,
    pub needs_you: u32,
    #[serde(default)]
    pub unread: u32,
    #[serde(default)]
    pub last_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Direct {
    pub role: String,
    pub needs_you: u32,
    /// A session of the role is running on one of its Direct threads: a dot on its mark.
    #[serde(default)]
    pub reading: bool,
    #[serde(default)]
    pub unread: u32,
    /// The newest post in a Direct thread with the role; none when the owner has no thread
    /// with it.
    #[serde(default)]
    pub last_at: Option<i64>,
    #[serde(default)]
    pub mark: Option<Mark>,
    /// `working`, `has_it`, or none.
    #[serde(default)]
    pub activity: Option<String>,
}

/// A role's mark: a glyph and a colour, by name, from the console's `marks.json`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Mark {
    pub glyph: String,
    pub colour: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Role {
    pub mark: Mark,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct System {
    pub state: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn nav_reads_the_fixture() {
        let fake = Fake::console();
        let nav = get(&fake, "https://yard.example.ts.net").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/nav"]);
        assert_eq!((nav.needs_you, nav.merged_today), (3, 31));
        assert_eq!(nav.works[0].slug, "eval");
        assert_eq!(
            nav.general,
            Counts {
                open: 2,
                needs_you: 1,
                unread: 1,
                last_at: Some(1_796_216_400_000),
            }
        );
        assert_eq!(nav.mark("surveyor").unwrap().glyph, "key");
        assert_eq!(nav.direct[3].unread, 1);
        assert_eq!(nav.direct[3].last_at, Some(1_796_214_180_000));
        assert_eq!(nav.direct[0].last_at, None);
        assert_eq!(nav.direct[0].role, "surveyor");
        assert_eq!(nav.system.state, "running");
    }
}
