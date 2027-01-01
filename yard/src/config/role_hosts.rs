//! `[roles.<name>] hosts` and `needs`: the machines a role's new work may be
//! placed on, in order, and the system each must report
//! (`docs/design/role-machines.md`, section 1).
//!
//! Edit for: what a list or a need may say, and the words that say a machine
//! does not meet one.

use super::*;

impl Role {
    /// Whether `hosts` and `needs` say something yard can act on.
    pub(super) fn check_hosts(&self, name: &str) -> Result<(), String> {
        let Some(hosts) = &self.hosts else {
            return match self.needs.is_empty() {
                true => Ok(()),
                false => Err(format!(
                    "[roles.{name}] needs is set without hosts: it chooses among the machines of \
                     that list"
                )),
            };
        };
        if self.host.is_some() {
            return Err(format!(
                "[roles.{name}] sets both host and hosts: host is one machine for all new work, \
                 hosts a list yardd chooses from; keep one"
            ));
        }
        if hosts.is_empty() {
            return Err(format!(
                "[roles.{name}] hosts is empty: the role could run nowhere; name a host or remove \
                 the key"
            ));
        }
        let mut seen = BTreeSet::new();
        if let Some(twice) = hosts.iter().find(|host| !seen.insert(*host)) {
            return Err(format!("[roles.{name}] hosts names {twice:?} twice"));
        }
        if self.needs.iter().any(|need| *need != self.needs[0]) {
            return Err(format!(
                "[roles.{name}] needs names two systems: no machine runs both"
            ));
        }
        Ok(())
    }

    /// The machine the config prefers for new work, if it names one.
    pub(super) fn first_host(&self) -> Option<&str> {
        self.hosts
            .iter()
            .flatten()
            .next()
            .or(self.host.as_ref())
            .map(String::as_str)
    }

    /// Why a machine whose system is `kind` does not meet `needs`, or `None`
    /// when it does. `None` as `kind` is one that has not said.
    pub(crate) fn unmet_need(&self, kind: Option<HostKind>) -> Option<String> {
        let need = self.needs.iter().find(|need| kind != Some(**need))?;
        Some(match kind {
            Some(kind) => format!("it runs {kind} and the role needs {need}"),
            None => format!("its system is not known and the role needs {need}"),
        })
    }
}

/// `needs` as written: a system by its own name, `linux` or `macos`, or by
/// the `mac` a worker reports.
pub(super) fn needs<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<HostKind>, D::Error> {
    let named = Vec::<String>::deserialize(from)?;
    let kind = |name: &String| match name.as_str() {
        "macos" => Ok(HostKind::Mac),
        other => HostKind::of(other).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "needs {other:?} is not a system yard knows: use \"linux\" or \"macos\""
            ))
        }),
    };
    named.iter().map(kind).collect()
}
