//! `GET /api/nav`: the left column.

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/nav`.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str) -> Result<Nav, ReadError> {
    super::read(fetch, &format!("{origin}/api/nav"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Nav {
    pub(crate) needs_you: u32,
    /// Answers roles recorded in the owner's name that wait to be confirmed.
    #[serde(default)]
    pub(crate) pending_answers: u32,
    pub(crate) merged_today: u32,
    /// The tickets not closed, for Home's count; `None` from a `yardd` that does not send it.
    #[serde(default)]
    pub(crate) open_tickets: Option<u32>,
    /// Whether live pages are on; off from a `yardd` that has none.
    #[serde(default)]
    pub(crate) pages: bool,
    pub(crate) works: Vec<Work>,
    /// Older services do not report routing information.
    #[serde(default)]
    pub(crate) triage: Option<String>,
    pub(crate) general: Counts,
    pub(crate) direct: Vec<Direct>,
    pub(crate) system: System,
    /// Each role's mark, for a role with no `direct` row.
    #[serde(default)]
    pub(crate) roles: std::collections::BTreeMap<String, Role>,
    #[serde(default)]
    pub(crate) owner: Owner,
    /// Roles no longer configured, for what they wrote; none from a `yardd` that does not send
    /// them. No mention, picker or list offers one.
    #[serde(default)]
    pub(crate) retired: std::collections::BTreeMap<String, Role>,
}

impl Nav {
    /// The mark of `role`, when the nav gives one.
    pub(crate) fn mark(&self, role: &str) -> Option<&Mark> {
        self.role(role).map(|r| &r.mark).or_else(|| {
            self.direct
                .iter()
                .find(|d| d.role == role)
                .and_then(|d| d.mark.as_ref())
        })
    }

    /// The entry of `role`, configured or retired.
    fn role(&self, role: &str) -> Option<&Role> {
        self.roles.get(role).or_else(|| self.retired.get(role))
    }

    /// Whether it names a role at all, configured or retired. One that names none tells nothing of
    /// the roles, so an open page keeps those it has.
    pub(crate) fn names_a_role(&self) -> bool {
        !self.roles.is_empty() || !self.retired.is_empty()
    }

    /// Every configured role, by id: those with a Direct row and those with only a mark.
    pub(crate) fn role_ids(&self) -> std::collections::BTreeSet<&str> {
        self.direct
            .iter()
            .map(|d| d.role.as_str())
            .chain(self.roles.keys().map(String::as_str))
            .collect()
    }

    /// Each role with a display name, configured or retired: its id and the name.
    pub(crate) fn display_names(&self) -> std::collections::BTreeMap<String, String> {
        self.roles
            .iter()
            .chain(&self.retired)
            .filter_map(|(id, r)| Some((id.clone(), r.name.clone()?)))
            .collect()
    }

    /// The content hash of the picture of `name`, a role or `owner`, when it has one.
    pub(crate) fn picture(&self, name: &str) -> Option<&str> {
        match name {
            "owner" => self.owner.picture.as_deref(),
            _ => self.role(name)?.picture.as_deref(),
        }
    }

    /// The content hash of what is drawn small for `name`: its close-up when it has one, else
    /// its picture.
    pub(crate) fn drawn(&self, name: &str) -> Option<&str> {
        let small = self.role(name).and_then(|r| r.small.as_deref());
        small
            .filter(|_| name != "owner")
            .or_else(|| self.picture(name))
    }

    /// Each name with a picture, the hash drawn small and whether that is a close-up: the roles,
    /// the retired ones, then the owner.
    pub(crate) fn pictures(&self) -> Vec<(&str, &str, bool)> {
        let roles = self
            .roles
            .iter()
            .chain(&self.retired)
            .filter_map(|(name, r)| {
                let small = r.small.as_deref();
                let hash = small.or(r.picture.as_deref())?;
                Some((name.as_str(), hash, small.is_some()))
            });
        roles
            .chain(self.owner.picture.as_deref().map(|h| ("owner", h, false)))
            .collect()
    }
}

/// A channel. The app reads neither `keeper` nor `kind`, which an older `yardd` may still send:
/// serde skips what the struct does not name, and the nav lists every channel in the order sent.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Work {
    pub(crate) slug: String,
    pub(crate) name: String,
    /// What belongs in it, in one line.
    #[serde(default)]
    pub(crate) scope: String,
    /// The stored answering role, including one no longer configured.
    #[serde(default)]
    pub(crate) answers: Option<String>,
    pub(crate) open: u32,
    pub(crate) needs_you: u32,
    #[serde(default)]
    pub(crate) unread: u32,
    #[serde(default)]
    pub(crate) last_at: Option<i64>,
    /// A hidden channel is not listed (Amendment 2026-12-06 (10)).
    #[serde(default)]
    pub(crate) hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Counts {
    pub(crate) open: u32,
    pub(crate) needs_you: u32,
    #[serde(default)]
    pub(crate) unread: u32,
    #[serde(default)]
    pub(crate) last_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Direct {
    pub(crate) role: String,
    pub(crate) needs_you: u32,
    /// A session of the role is running on one of its Direct threads: a dot on its mark.
    #[serde(default)]
    pub(crate) reading: bool,
    #[serde(default)]
    pub(crate) unread: u32,
    /// The newest post in a Direct thread with the role; none when the owner has no thread
    /// with it.
    #[serde(default)]
    pub(crate) last_at: Option<i64>,
    #[serde(default)]
    pub(crate) mark: Option<Mark>,
    /// What the role's jobs say of it; none for a role not run as jobs.
    #[serde(default)]
    pub(crate) state: Option<RoleState>,
    /// The models the role lists for the owner's pick; empty when it takes none, and from a
    /// server that has no picks.
    #[serde(default)]
    pub(crate) models: Vec<String>,
    /// The efforts it lists, likewise.
    #[serde(default)]
    pub(crate) efforts: Vec<String>,
}

/// A role's state under Direct (console-api.md, `direct[].state`).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RoleState {
    Working,
    Idle,
    Stuck,
}

impl RoleState {
    pub(crate) fn word(self) -> &'static str {
        match self {
            RoleState::Working => "working",
            RoleState::Idle => "idle",
            RoleState::Stuck => "stuck",
        }
    }
}

/// A role's mark: a glyph and a colour, by name, from the console's `marks.json`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Mark {
    pub(crate) glyph: String,
    pub(crate) colour: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Role {
    /// Whether this role can receive an untagged channel thread.
    #[serde(default)]
    pub(crate) takes_activations: Option<bool>,
    /// The display name, when the role has set one (console-api.md, Display names).
    #[serde(default)]
    pub(crate) name: Option<String>,
    pub(crate) mark: Mark,
    /// The content hash of the role's picture (Amendment 2026-12-05 (6)).
    #[serde(default)]
    pub(crate) picture: Option<String>,
    /// The content hash of the close-up drawn in its place at small sizes (t-2741).
    #[serde(default)]
    pub(crate) small: Option<String>,
}

/// The owner's own entry.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub(crate) struct Owner {
    /// The content hash of the owner's picture.
    #[serde(default)]
    pub(crate) picture: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct System {
    pub(crate) state: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn nav_reads_channels_without_legacy_fields() {
        let fake = Fake::console();
        let mut body: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        for work in body["works"].as_array_mut().unwrap() {
            work.as_object_mut().unwrap().remove("keeper");
            work.as_object_mut().unwrap().remove("kind");
        }
        fake.serve("/api/nav", body.to_string());
        let nav = get(&fake, "https://yard.example.ts.net").unwrap();
        assert!(!nav.works.is_empty());
    }

    #[test]
    fn nav_reads_the_fixture() {
        let fake = Fake::console();
        let nav = get(&fake, "https://yard.example.ts.net").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/nav"]);
        assert_eq!((nav.needs_you, nav.merged_today), (4, 31));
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
        assert!(nav.pictures().is_empty(), "no picture in the fixture");
    }

    /// An older `yardd` sends no `retired`: the shared fixture has the field, so it is taken out.
    #[test]
    fn a_nav_without_retired_reads_as_the_same_nav_with_none_retired() {
        let whole: Nav = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        let mut body: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        let sent = body.as_object_mut().unwrap().remove("retired");
        assert!(sent.is_some(), "the fixture was to have the field");
        let nav: Nav = serde_json::from_value(body).unwrap();
        assert!(nav.retired.is_empty());
        assert_eq!(nav.mark("surveyor").unwrap().glyph, "key");
        assert_eq!(nav, whole);
    }

    #[test]
    fn nav_reads_the_pictures_hashes() {
        let mut body: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        body["roles"]["design"]["picture"] = "d1".into();
        body["owner"]["picture"] = "0a".into();
        let nav: Nav = serde_json::from_value(body).unwrap();
        assert_eq!(nav.picture("design"), Some("d1"));
        assert_eq!(nav.picture("owner"), Some("0a"));
        assert_eq!(nav.picture("surveyor"), None);
        assert_eq!(
            nav.pictures(),
            [("design", "d1", false), ("owner", "0a", false)]
        );
    }

    #[test]
    fn a_retired_role_keeps_its_name_mark_and_picture_and_is_no_role_to_offer() {
        let mut body: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        body["retired"] = serde_json::json!({"surveyor2": {
            "name": "Lantern", "picture": "e1", "mark": {"glyph": "key", "colour": "green"},
        }});
        let nav: Nav = serde_json::from_value(body).unwrap();
        assert_eq!(nav.picture("surveyor2"), Some("e1"));
        assert_eq!(nav.pictures(), [("surveyor2", "e1", false)]);
        assert_eq!(nav.mark("surveyor2").unwrap().glyph, "key");
        assert_eq!(nav.display_names()["surveyor2"], "Lantern");
        assert!(!nav.role_ids().contains("surveyor2"));
    }
}
