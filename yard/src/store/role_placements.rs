//! Durable role defaults, subject placements and immutable job routes
//! (role-machines.md section 1). Remote placement is behind
//! `ParkRouting::remote_roles`, which only tests turn on.
//!
//! Edit for: placement resolution, owner/admin gates and route snapshots.
//! Moves are in `role_moves.rs`.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{Activation, Store, StoreError, Subject, SubjectKind};
use crate::values::authority::Actor;

/// A selected machine, not evidence that a process runs there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Placement {
    pub host: String,
    pub generation: i64,
}

/// Internal routing data: account and socket must not appear in public labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleRoute {
    pub key: String,
    pub placement: Placement,
    pub account: Option<String>,
    pub runner: Option<String>,
    pub mapping_revision: String,
}

/// A role as the administrator's config maps it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoleMapping {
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
pub(crate) struct RemoteMapping {
    pub uid: u32,
    /// Checked by the target at each launch; not part of the route.
    pub policy_digest: String,
}

impl RoleMapping {
    /// A content revision of the account mapping. No uid lookup here:
    /// account provisioning/preflight owns that check.
    pub(crate) fn revision(&self) -> Result<String, StoreError> {
        Ok(match &self.remote {
            Some(remote) => serde_json::to_string(&(&self.account, &self.runner, remote.uid))?,
            None => serde_json::to_string(&(&self.account, &self.runner))?,
        })
    }
}

impl RoleRoute {
    /// The account's uid on the other host, as the mapping gave it when the
    /// route was saved; `None` for a route on `yardd`'s own machine.
    pub(crate) fn remote_uid(&self) -> Option<u32> {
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

    pub(super) fn local_placement_host(&self, host: &str) -> Result<(), StoreError> {
        if host.is_empty() || (host != self.routing.role_host && !self.routing.remote_roles.is_on())
        {
            return Err(StoreError::Activation(
                "remote role placement is not enabled; no fallback host is chosen".into(),
            ));
        }
        Ok(())
    }

    /// `yard role host`: the machine for subjects with no saved placement.
    /// No role grant bypasses the gate.
    pub(crate) fn set_role_host(
        &self,
        actor: &Actor,
        role: &str,
        host: &str,
    ) -> Result<(), StoreError> {
        authorized(actor)?;
        self.local_placement_host(host)?;
        self.known_role(role)?;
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
    pub(crate) fn set_role_subject_host(
        &self,
        actor: &Actor,
        role: &str,
        subject: Subject,
        host: &str,
    ) -> Result<(), StoreError> {
        authorized(actor)?;
        self.local_placement_host(host)?;
        self.known_role(role)?;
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
            Ok(())
        })
    }

    pub(crate) fn role_default_host(&self, role: &str) -> Result<String, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE((SELECT host FROM role_defaults WHERE role = ?1),
                            (SELECT host FROM activation_host))",
            [role],
            |row| row.get(0),
        )?)
    }

    /// Called in the transaction which queues the activation.
    pub(super) fn place_activation(
        &self,
        id: i64,
        role: &str,
        subject: Subject,
    ) -> Result<(), StoreError> {
        let host = self.role_default_host(role)?;
        let placement = if let Some(subject) = self.placement_subject(subject)? {
            self.conn.execute(
                "INSERT OR IGNORE INTO role_placements (role, subject, host, generation)
                 VALUES (?1, ?2, ?3, 1)",
                params![role, subject, host],
            )?;
            self.conn.query_row(
                "SELECT host, generation FROM role_placements WHERE role = ?1 AND subject = ?2",
                params![role, subject],
                |row| {
                    Ok(Placement {
                        host: row.get(0)?,
                        generation: row.get(1)?,
                    })
                },
            )?
        } else {
            Placement {
                host,
                generation: 1,
            }
        };
        self.conn.execute(
            "INSERT INTO activation_placements (activation, host, generation) VALUES (?1, ?2, ?3)",
            params![id, placement.host, placement.generation],
        )?;
        Ok(())
    }

    pub(crate) fn activation_placement(&self, id: i64) -> Result<Placement, StoreError> {
        Ok(self.conn.query_row(
            "SELECT host, generation FROM activation_placements WHERE activation = ?1",
            [id],
            |row| {
                Ok(Placement {
                    host: row.get(0)?,
                    generation: row.get(1)?,
                })
            },
        )?)
    }

    /// A late result belongs to its historical activation, never to a newer
    /// placement of the same role/thread. Non-thread snapshots do not move.
    pub(crate) fn activation_placement_current(&self, id: i64) -> Result<bool, StoreError> {
        let row = self.activation(id)?;
        let saved = self.activation_placement(id)?;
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

    pub(crate) fn role_route(&self, id: i64) -> Result<Option<RoleRoute>, StoreError> {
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
    pub(crate) fn bind_role_route(
        &self,
        row: &Activation,
        mapping: &RoleMapping,
        service_host: &str,
    ) -> Result<(), StoreError> {
        let placement = self.activation_placement(row.id)?;
        // Existing local routes remain observable after the service default
        // changes. Only a new binding must be local to the current service;
        // the full saved-route comparison below still refuses redirection.
        if self.role_route(row.id)?.is_none()
            && placement.host != service_host
            && !self.routing.remote_roles.is_on()
        {
            return Err(StoreError::Activation(
                "saved role placement is not local; remote execution is not enabled".into(),
            ));
        }
        if placement.host != service_host && self.role_route(row.id)?.is_none() {
            // A local account is never saved as another machine's.
            if mapping.remote.is_none() {
                return Err(StoreError::Activation(format!(
                    "role {} has no account mapping for host {}",
                    row.role, placement.host
                )));
            }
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
