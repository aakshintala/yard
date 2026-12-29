//! Shared role lists, selectors and permission vocabulary; enforcement stays in yard.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer};

/// A wider credential not every role holds (identities.md section 1).
/// Every other row of the table is every role's: since identities.md
/// ticket 17, `workflows` is the one grant, and any other name fails the
/// config load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Grant {
    /// A `gh-token` carrying `workflows` (section 5).
    Workflows,
}

/// The grants identities.md ticket 17 removed: their commands are every
/// role's now.
const REMOVED_GRANTS: [&str; 11] = [
    "close",
    "tier",
    "block",
    "run",
    "pause",
    "settle",
    "models",
    "cancel",
    "caps",
    "caps_lower",
    "cache",
];

impl<'de> Deserialize<'de> for Grant {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Grant, D::Error> {
        let name = String::deserialize(deserializer)?;
        match name.as_str() {
            "workflows" => Ok(Grant::Workflows),
            removed if REMOVED_GRANTS.contains(&removed) => Err(serde::de::Error::custom(format!(
                "grant `{removed}` is gone: every role holds every role command since \
                 identities.md ticket 17, and `workflows` is the one grant left"
            ))),
            other => Err(serde::de::Error::custom(format!(
                "unknown grant `{other}`: `workflows` is the one grant (identities.md ticket 17)"
            ))),
        }
    }
}

/// How far yardd holds an actor to what it may do. `off`: every request
/// runs as before tokens. `warn`: the same, and a `--by` or `--holder` that
/// differs from the actor, and every request the table would refuse, is
/// logged. `on`: those are refused. `on` is a config error while yardd runs
/// jobs or checks as its own children, which makes them admin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Enforce {
    #[default]
    Off,
    Warn,
    On,
}

/// What names the repo a condition is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoOf<'a> {
    /// The repo itself, by name.
    Repo(&'a str),
    /// A ticket of the repo, by id.
    Ticket(&'a str),
}

/// The roles whose tokens were once stored under a bare name, with no
/// `role:` before it: for reading those old rows only. They are not roles
/// unless `[roles]` names them.
pub(crate) const BARE_TOKEN_ROLES: [&str; 3] = ["surveyor", "flywheel", "switchyard"];

/// One role or a list of roles, as an `[alerts]` key takes them. The first
/// takes the alert; each of the others gets a copy, and the copy is closed
/// with the alert. A role named twice counts once. Empty is a key the file
/// leaves out, until the load fills it (`Alerts::fill`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleList(Vec<String>);

impl RoleList {
    pub fn of(names: &[&str]) -> RoleList {
        RoleList(names.iter().map(|name| name.to_string()).collect())
    }

    /// The role that takes the alert, or `""` for a key not filled.
    pub(crate) fn first(&self) -> &str {
        self.0.first().map_or("", String::as_str)
    }

    /// The roles sent the same.
    pub(crate) fn rest(&self) -> &[String] {
        self.0.get(1..).unwrap_or_default()
    }

    pub(crate) fn names(&self) -> &[String] {
        &self.0
    }

    /// The list as the file writes it: a name alone, or an array of names.
    pub(crate) fn value(&self) -> toml::Value {
        match self.0.as_slice() {
            [name] => toml::Value::String(name.clone()),
            names => toml::Value::Array(names.iter().cloned().map(toml::Value::String).collect()),
        }
    }
}

impl PartialEq<&str> for RoleList {
    fn eq(&self, other: &&str) -> bool {
        self.0.len() == 1 && self.0[0] == *other
    }
}

impl<'de> Deserialize<'de> for RoleList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RoleList, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany {
            One(String),
            Many(Vec<String>),
        }
        let listed = match OneOrMany::deserialize(deserializer)
            .map_err(|_| D::Error::custom("a role's name or a list of role names"))?
        {
            OneOrMany::One(name) => vec![name],
            OneOrMany::Many(names) => names,
        };
        // A role named twice takes one alert and one copy.
        let mut names: Vec<String> = Vec::with_capacity(listed.len());
        for name in listed {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if names.is_empty() {
            return Err(D::Error::custom("an empty list names no role"));
        }
        Ok(RoleList(names))
    }
}

/// Who a request runs as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    /// The owner, proved by a passkey on the console. The socket never
    /// resolves to it.
    Owner,
    /// The peer runs as yardd's own uid.
    Admin,
    /// A live token's identity: `role:surveyor`, `worker:mac`, `lane:t-1`.
    Identity(String),
    /// Another uid with no valid token. No rule counts it.
    Uid(u32),
}

impl Actor {
    /// The name records carry: a role's is its bare name.
    pub(crate) fn name(&self) -> String {
        match self {
            Actor::Owner => OWNER.to_string(),
            Actor::Admin => "admin".to_string(),
            Actor::Identity(name) => role_of(name).unwrap_or(name).to_string(),
            Actor::Uid(uid) => format!("uid:{uid}"),
        }
    }
}

/// The role an identity `role:<name>` names.
pub(crate) fn role_of(identity: &str) -> Option<&str> {
    identity.strip_prefix("role:")
}

/// The owner's name on the board.
pub const OWNER: &str = "owner";

/// The name admin's values are stored under.
pub(crate) const ADMIN: &str = "admin";
