//! Durable role defaults, subject placements and immutable job routes
//! (role-machines.md section 1). Another machine is taken only as
//! `ParkRouting::remote_hosts` allows it.
//!
//! Edit for: placement resolution, owner/admin gates and route snapshots.
//! Moves are in `role_moves.rs`.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{Activation, Store, StoreError, Subject, SubjectKind};
use crate::values::authority::Actor;
use crate::values::host_names::shown_host;

/// A selected machine, not evidence that a process runs there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Placement {
    pub host: String,
    pub generation: i64,
}

/// Internal routing data: account and socket must not appear in public labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleRoute {
    pub key: String,
    pub placement: Placement,
    pub account: Option<String>,
    pub runner: Option<String>,
    pub mapping_revision: String,
}

/// A role as the administrator's config maps it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleMapping {
    pub account: Option<String>,
    /// The path of the account's runner socket.
    pub runner: Option<String>,
    /// What only a mapping on another host has.
    pub remote: Option<RemoteMapping>,
    /// Whether the config grants the role anything.
    pub granted: bool,
}

/// What `yardd` cannot look up of an account on another host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMapping {
    pub uid: u32,
    /// Checked by the target at each launch; not part of the route.
    pub policy_digest: String,
}

impl RoleMapping {
    /// A content revision of the account mapping. No uid lookup here:
    /// account provisioning/preflight owns that check.
    pub fn revision(&self) -> Result<String, StoreError> {
        Ok(match &self.remote {
            Some(remote) => serde_json::to_string(&(&self.account, &self.runner, remote.uid))?,
            None => serde_json::to_string(&(&self.account, &self.runner))?,
        })
    }
}

impl RoleRoute {
    /// The account's uid on the other host, as the mapping gave it when the
    /// route was saved; `None` for a route on `yardd`'s own machine.
    pub fn remote_uid(&self) -> Option<u32> {
        serde_json::from_str::<(String, String, u32)>(&self.mapping_revision)
            .ok()
            .map(|(_, _, uid)| uid)
    }
}

pub(super) fn authorized(actor: &Actor) -> Result<(), StoreError> {
    match actor {
        Actor::Owner | Actor::Admin => Ok(()),
        _ => Err(StoreError::Activation(
            "only the owner or admin may change role placement".into(),
        )),
    }
}

/// A list of machines as a refusal names them.
fn shown_list(hosts: &[String]) -> String {
    let shown: Vec<_> = hosts.iter().map(|host| shown_host(host)).collect();
    shown.join(", ")
}

impl Store {
    /// The routing is administrator-owned. Reload changes defaults, never saved
    /// subjects or queued activation snapshots. A default chosen with
    /// `yard role host` stands until the config's own value changes.
    pub(super) fn sync_role_defaults(
        &self,
        routing: &super::ParkRouting,
    ) -> Result<(), StoreError> {
        // Read before taking a write lock: ordinary configured readers do
        // not write when defaults already match.
        let saved_host: String =
            self.conn
                .query_row("SELECT host FROM activation_host", [], |row| row.get(0))?;
        let host_changed = !routing.role_host.is_empty() && saved_host != routing.role_host;
        let mut changed = host_changed;
        for (role, host) in &routing.role_hosts {
            let saved: Option<String> = self
                .conn
                .query_row(
                    "SELECT configured FROM role_defaults WHERE role = ?1",
                    [role],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            changed |= saved.as_ref() != Some(host);
        }
        if !changed {
            return Ok(());
        }
        self.joined(|| {
            if host_changed {
                self.set_activation_host(&routing.role_host)?;
            }
            for (role, host) in &routing.role_hosts {
                self.conn.execute(
                    "INSERT INTO role_defaults (role, host, configured) VALUES (?1, ?2, ?2)
                     ON CONFLICT(role) DO UPDATE
                     SET host = excluded.host, configured = excluded.configured
                     WHERE configured IS NOT excluded.configured",
                    params![role, host],
                )?;
            }
            Ok(())
        })
    }

    pub(super) fn known_role(&self, role: &str) -> Result<(), StoreError> {
        if !self.routing.roles.iter().any(|name| name == role) {
            return Err(StoreError::Activation(format!("unknown role {role}")));
        }
        Ok(())
    }

    /// Refuse a machine `role` may not be placed on, saying why. No other
    /// machine is chosen in its place.
    pub(super) fn placement_host_allowed(&self, role: &str, host: &str) -> Result<(), StoreError> {
        if !host.is_empty() && host == self.routing.role_host {
            return Ok(());
        }
        let key = (role.to_string(), host.to_string());
        let why = match self.routing.remote_hosts.get(&key) {
            Some(Ok(())) => return Ok(()),
            Some(Err(why)) => why.clone(),
            None => format!("host {host:?} names no configured host"),
        };
        Err(StoreError::Activation(why))
    }

    /// The machines of `role`'s list, first choice first; `None` for a role
    /// that has no list.
    fn host_list(&self, role: &str) -> Option<&[String]> {
        self.routing.role_lists.get(role).map(Vec::as_slice)
    }

    /// Refuse a machine someone chose by hand for `role`: one it may not be
    /// placed on, or outside its list.
    pub(super) fn host_choosable(&self, role: &str, host: &str) -> Result<(), StoreError> {
        self.placement_host_allowed(role, host)?;
        match self.host_list(role) {
            Some(list) if !list.iter().any(|listed| listed == host) => {
                Err(StoreError::Activation(format!(
                    "{} is not in the hosts list of role {role} ({})",
                    shown_host(host),
                    shown_list(list)
                )))
            }
            _ => Ok(()),
        }
    }

    /// `yard role host`: the machine for subjects with no saved placement.
    /// No role grant bypasses what a machine needs.
    pub fn set_role_host(&self, actor: &Actor, role: &str, host: &str) -> Result<(), StoreError> {
        authorized(actor)?;
        self.known_role(role)?;
        if let Some(list) = self.host_list(role) {
            return Err(StoreError::Activation(format!(
                "role {role} takes its machines from its hosts list ({}): edit `hosts` in its \
                 config, or choose one thread's with --subject",
                shown_list(list)
            )));
        }
        self.placement_host_allowed(role, host)?;
        self.conn.execute(
            "INSERT INTO role_defaults (role, host) VALUES (?1, ?2)
             ON CONFLICT(role) DO UPDATE SET host = excluded.host",
            params![role, host],
        )?;
        Ok(())
    }

    /// Post and topic aliases share the thread's root, including a Direct
    /// root; a Direct conversation as a whole is never the placement key.
    pub(super) fn placement_subject(&self, subject: Subject) -> Result<Option<String>, StoreError> {
        match (subject.kind, subject.id) {
            (SubjectKind::Topic | SubjectKind::Post, Some(id)) => match self.topic_root(id) {
                Ok(root) => Ok(Some(format!("topic:{}", root.id))),
                Err(StoreError::NotInTopic(_)) => Ok(None),
                Err(error) => Err(error),
            },
            _ => Ok(None),
        }
    }

    /// Only an unqueued, never-launched subject can receive an override here.
    /// Moving live/returning work is `Store::move_role`.
    pub fn set_role_subject_host(
        &self,
        actor: &Actor,
        role: &str,
        subject: Subject,
        host: &str,
    ) -> Result<(), StoreError> {
        authorized(actor)?;
        self.known_role(role)?;
        self.host_choosable(role, host)?;
        let subject = self.placement_subject(subject)?.ok_or_else(|| {
            StoreError::Activation("only threads have placement overrides".into())
        })?;
        self.joined(|| {
            let saved: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM role_placements WHERE role = ?1 AND subject = ?2)",
                params![role, subject], |row| row.get(0),
            )?;
            if saved {
                return Err(StoreError::Activation(
                    "subject already has a placement; `yard role move` moves it after a confirmed stop".into(),
                ));
            }
            self.conn.execute(
                "INSERT INTO role_placements (role, subject, host, generation) VALUES (?1, ?2, ?3, 1)",
                params![role, subject, host],
            )?;
            self.placed_by_hand(role, &subject)
        })
    }

    /// Where `role`'s new work goes by default. Of a role with a list this is
    /// only its first choice: the engine picks the machine of each work.
    pub fn role_default_host(&self, role: &str) -> Result<String, StoreError> {
        if let Some(first) = self.host_list(role).and_then(<[String]>::first) {
            return Ok(first.clone());
        }
        Ok(self.conn.query_row(
            "SELECT COALESCE((SELECT host FROM role_defaults WHERE role = ?1),
                            (SELECT host FROM activation_host))",
            [role],
            |row| row.get(0),
        )?)
    }

    /// Whether new work of `role` has no machine free of a startup hold.
    pub(super) fn every_host_held(&self, role: &str) -> Result<bool, StoreError> {
        let Some(list) = self.host_list(role) else {
            return self.activations_held_on(&self.role_default_host(role)?);
        };
        for host in list {
            if !self.activations_held_on(host)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Called in the transaction which queues the activation. New work of a
    /// role with a list is left with no placement: the engine gives it one
    /// when a machine of the list can take it ([`Store::place_waiting`]).
    pub(super) fn place_activation(
        &self,
        id: i64,
        role: &str,
        subject: Subject,
    ) -> Result<(), StoreError> {
        let subject = self.placement_subject(subject)?;
        if self.host_list(role).is_some() {
            return match self.saved_placement(role, subject.as_deref())? {
                Some(saved) => self.save_placement(id, &saved),
                None => Ok(()),
            };
        }
        self.place_on(id, role, subject.as_deref(), &self.role_default_host(role)?)
            .map(drop)
    }

    /// The machine the thread `subject` already has; `None` for none, and for
    /// work of no thread.
    fn saved_placement(
        &self,
        role: &str,
        subject: Option<&str>,
    ) -> Result<Option<Placement>, StoreError> {
        match subject {
            Some(subject) => self.thread_placement(role, subject),
            None => Ok(None),
        }
    }

    /// Place a queued activation on its thread's machine, or on `host` when
    /// it has none, which is then the thread's.
    fn place_on(
        &self,
        id: i64,
        role: &str,
        subject: Option<&str>,
        host: &str,
    ) -> Result<Placement, StoreError> {
        let placement = match self.saved_placement(role, subject)? {
            Some(saved) => saved,
            None => {
                if let Some(subject) = subject {
                    self.conn.execute(
                        "INSERT INTO role_placements (role, subject, host, generation)
                         VALUES (?1, ?2, ?3, 1)",
                        params![role, subject, host],
                    )?;
                }
                Placement {
                    host: host.to_string(),
                    generation: 1,
                }
            }
        };
        self.save_placement(id, &placement)?;
        Ok(placement)
    }

    fn save_placement(&self, id: i64, placement: &Placement) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO activation_placements (activation, host, generation) VALUES (?1, ?2, ?3)",
            params![id, placement.host, placement.generation],
        )?;
        Ok(())
    }

    /// The queued activations with no machine yet, oldest first.
    pub fn unplaced_activations(&self) -> Result<Vec<Activation>, StoreError> {
        let ids = self
            .conn
            .prepare(
                "SELECT id FROM activations WHERE state = 'queued'
                 AND NOT EXISTS (SELECT 1 FROM activation_placements WHERE activation = id)
                 ORDER BY queued_at, id",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<i64>, _>>()?;
        ids.into_iter().map(|id| self.activation(id)).collect()
    }

    /// Give an unplaced activation the machine its thread got since it was
    /// queued, or its role's default when the role has no list any more.
    /// `false` when it still has to wait for one of the list.
    pub fn settle_placement(&self, row: &Activation) -> Result<bool, StoreError> {
        let subject = self.placement_subject(row.subject()?)?;
        self.joined(|| {
            if self.host_list(&row.role).is_some()
                && self
                    .saved_placement(&row.role, subject.as_deref())?
                    .is_none()
            {
                return Ok(false);
            }
            let host = self.role_default_host(&row.role)?;
            self.place_on(row.id, &row.role, subject.as_deref(), &host)?;
            Ok(true)
        })
    }

    /// Place an unplaced activation on `host`, a machine of its role's list
    /// the engine found able to take it. Its thread's own machine wins when
    /// one was saved meanwhile. Returns where it was placed.
    pub fn place_waiting(&self, row: &Activation, host: &str) -> Result<Placement, StoreError> {
        let subject = self.placement_subject(row.subject()?)?;
        self.joined(|| {
            self.host_choosable(&row.role, host)?;
            self.place_on(row.id, &row.role, subject.as_deref(), host)
        })
    }

    /// Where an activation is placed; `None` for new work that still waits
    /// for a machine of its role's list, and has run nowhere.
    pub fn placed(&self, id: i64) -> Result<Option<Placement>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT host, generation FROM activation_placements WHERE activation = ?1",
                [id],
                |row| {
                    Ok(Placement {
                        host: row.get(0)?,
                        generation: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// [`Store::placed`] of an activation that must have a machine.
    pub fn activation_placement(&self, id: i64) -> Result<Placement, StoreError> {
        self.placed(id)?
            .ok_or_else(|| StoreError::Activation(format!("A-{id} waits for a machine")))
    }

    /// A late result belongs to its historical activation, never to a newer
    /// placement of the same role/thread. Non-thread snapshots do not move.
    pub fn activation_placement_current(&self, id: i64) -> Result<bool, StoreError> {
        let row = self.activation(id)?;
        // One that got no machine ran nowhere, so nothing took its place.
        let Some(saved) = self.placed(id)? else {
            return Ok(true);
        };
        if let Some(route) = self.role_route(id)?
            && route.placement != saved
        {
            return Ok(false);
        }
        let Some(subject) = self.placement_subject(row.subject()?)? else {
            return Ok(true);
        };
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM role_placements
             WHERE role = ?1 AND subject = ?2 AND host = ?3 AND generation = ?4)",
            params![row.role, subject, saved.host, saved.generation],
            |row| row.get(0),
        )?)
    }

    pub fn role_route(&self, id: i64) -> Result<Option<RoleRoute>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT key, host, generation, account, runner, mapping_revision FROM role_routes WHERE activation = ?1",
            [id], |row| Ok(RoleRoute {
                key: row.get(0)?,
                placement: Placement { host: row.get(1)?, generation: row.get(2)? },
                account: row.get(3)?, runner: row.get(4)?, mapping_revision: row.get(5)?,
            }),
        ).optional()?)
    }

    /// Bind before any runner call, to the row's role as `mapping` has it.
    /// A changed mapping cannot redirect the key.
    pub fn bind_role_route(
        &self,
        row: &Activation,
        mapping: &RoleMapping,
        service_host: &str,
    ) -> Result<(), StoreError> {
        let placement = self.activation_placement(row.id)?;
        // Existing local routes remain observable after the service default
        // changes. Only a new binding must be local to the current service;
        // the full saved-route comparison below still refuses redirection.
        if placement.host != service_host && self.role_route(row.id)?.is_none() {
            // A local account is never saved as another machine's.
            if mapping.remote.is_none() {
                return Err(StoreError::Activation(format!(
                    "role {} has no account mapping for host {}",
                    row.role, placement.host
                )));
            }
            self.placement_host_allowed(&row.role, &placement.host)?;
        }
        let route = RoleRoute {
            key: row.job_key(),
            placement,
            account: mapping.account.clone(),
            runner: mapping.runner.clone(),
            mapping_revision: mapping.revision()?,
        };
        self.joined(|| {
            if let Some(saved) = self.role_route(row.id)? {
                if saved != route {
                    return Err(StoreError::Activation(
                        "role job route changed; restore its original account and runner before continuing".into(),
                    ));
                }
                return Ok(());
            }
            self.conn.execute(
                "INSERT INTO role_routes (activation, key, host, generation, account, runner, mapping_revision)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![row.id, route.key, route.placement.host, route.placement.generation,
                    route.account, route.runner, route.mapping_revision],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
