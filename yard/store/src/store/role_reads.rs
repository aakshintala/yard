//! Public machine labels for role reads (role-machines.md section 9).
//! Edit for: selected versus immutable routes, delivery and host holds. Never
//! expose the account name, runner socket or mapping revision from a route.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::{Activation, ActivationState, Store, StoreError};
use crate::values::host_names::shown_host;

impl Store {
    /// A binding is an intended launch route, not proof of a running process.
    /// Only a started activation has an actual route; ended rows retain it.
    pub fn activation_machines(&self, row: &Activation) -> Result<Value, StoreError> {
        let selected = self
            .conn
            .query_row(
                "SELECT host, generation FROM activation_placements WHERE activation = ?1",
                [row.id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?;
        let route = self.role_route(row.id)?;
        let actual = route.as_ref().filter(|_| row.started_at.is_some());
        let host = actual
            .map(|r| r.placement.host.as_str())
            .or_else(|| selected.as_ref().map(|p| p.0.as_str()));
        let held = host
            .map(|h| self.activations_held_on(h))
            .transpose()?
            .unwrap_or(false);
        let subject = self.placement_subject(row.subject()?)?;
        let moving: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM role_moves WHERE role = ?1 AND subject = ?2 AND state = 'pending')",
            params![row.role, subject], |r| r.get(0),
        )?;
        let remote = host.is_some_and(|h| h != self.routing.role_host);
        let connected = host
            .map(|h| self.host_connected(h))
            .transpose()?
            .unwrap_or(false);
        // Persisted disconnect time is not a heartbeat. Runtime host reads
        // supply their live last acknowledgement; historical reads stay unknown.
        let last_seen: Option<String> = None;
        let remote_reason = if row.state == ActivationState::Queued && remote {
            let cause = if held {
                Some("startup".to_string())
            } else {
                match self.activation_hold(row.id)? {
                    Some((cause, _)) => Some(cause),
                    None if row.held.is_some() => Some("route".to_string()),
                    None => {
                        self.shared_remote_activation_hold(&row.role, host.unwrap_or_default())?
                    }
                }
            };
            let labels = self.labels()?;
            cause.map(|cause| {
                Self::remote_hold_words(&row.role, host.unwrap_or_default(), &cause, &labels).0
            })
        } else {
            None
        };
        let (state, reason) = match row.state {
            ActivationState::Ended => ("ended", None),
            ActivationState::Running if row.stop_requested_at.is_some() || moving => {
                ("stop pending", Some("waiting for confirmed termination"))
            }
            // The store cannot attest to a remote process's current liveness.
            ActivationState::Running if remote && !connected => (
                "unknown",
                Some("machine unreachable; session state unknown"),
            ),
            ActivationState::Running => ("running", None),
            ActivationState::Queued if moving => ("blocked", Some("thread move is stop pending")),
            ActivationState::Queued if remote_reason.is_some() => {
                ("blocked", remote_reason.as_deref())
            }
            ActivationState::Queued if held => (
                "blocked",
                Some("startup failure hold; use yard activation resume --host"),
            ),
            ActivationState::Queued if row.held.is_some() => ("blocked", row.held.as_deref()),
            ActivationState::Queued
                if host.is_none() && self.routing.role_lists.contains_key(&row.role) =>
            {
                (
                    "queued",
                    Some("no machine chosen yet: one of the role's hosts takes it when it starts"),
                )
            }
            ActivationState::Queued if remote && !connected => (
                "waiting for machine",
                Some("machine unreachable; no fallback host is chosen"),
            ),
            ActivationState::Queued => ("queued", None),
        };
        let mut statement = self.conn.prepare(
            "SELECT id, item, state, sending FROM sends WHERE activation = ?1 ORDER BY id",
        )?;
        let deliveries = statement
            .query_map([row.id], |r| {
                let state: String = r.get(2)?;
                let sending: bool = r.get(3)?;
                Ok(
                    json!({"id": r.get::<_, i64>(0)?, "item": r.get::<_, String>(1)?,
                "state": if state == "pending" && sending { "uncertain" } else { &state }}),
                )
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let delivery_state = if deliveries.iter().any(|d| d["state"] == "uncertain") {
            Some("uncertain")
        } else if deliveries.iter().any(|d| d["state"] == "pending") {
            Some("pending")
        } else if row.state == ActivationState::Queued {
            Some(if remote {
                "waiting for machine"
            } else {
                "pending"
            })
        } else {
            None
        };
        Ok(json!({
            "delivery_state": delivery_state, "last_seen": last_seen,
            "selected_host": selected.as_ref().map(|p| shown_host(&p.0)),
            "generation": selected.as_ref().map(|p| p.1),
            "actual_host": actual.map(|r| shown_host(&r.placement.host)),
            "actual_generation": actual.map(|r| r.placement.generation),
            "account_label": actual.map(|r| if r.account.is_some() { "role account" } else { "legacy shared account" }),
            "state": state, "blocking_reason": reason, "deliveries": deliveries,
        }))
    }

    /// Human and JSON output share the same projection.
    pub fn activation_machine_words(&self, row: &Activation) -> Result<String, StoreError> {
        let value = self.activation_machines(row)?;
        let shown = |key: &str| value[key].as_str().unwrap_or("unknown");
        let reason = value["blocking_reason"]
            .as_str()
            .map(|r| format!("; {r}"))
            .unwrap_or_default();
        let generation = value["generation"]
            .as_i64()
            .map_or("unknown".into(), |g| g.to_string());
        let delivery = value["delivery_state"]
            .as_str()
            .unwrap_or("no pending delivery");
        Ok(format!(
            "selected {}; actual {}; {}{reason}; generation {generation}; account {}; delivery {delivery}",
            shown("selected_host"),
            shown("actual_host"),
            shown("state"),
            shown("account_label")
        ))
    }

    /// Adds fields without changing the existing activation JSON envelope.
    pub fn activation_read(&self, row: &Activation) -> Result<Value, StoreError> {
        let mut value = serde_json::to_value(row)?;
        value["machines"] = self.activation_machines(row)?;
        Ok(value)
    }

    /// Saved placements are distinct from the default, even when equal to it.
    pub fn role_machines(&self, role: &str) -> Result<Value, StoreError> {
        let active_ids = self.role_active_ids(Some(role))?;
        let mut subjects = std::collections::BTreeSet::new();
        for id in &active_ids {
            if let Some(subject) = self.placement_subject(self.activation(*id)?.subject()?)? {
                subjects.insert(subject);
            }
        }
        let mut statement = self.conn.prepare(
            "SELECT subject FROM role_moves INDEXED BY role_moves_pending WHERE role = ?1 AND state = 'pending'"
        )?;
        for subject in statement.query_map([role], |r| r.get::<_, String>(0))? {
            subjects.insert(subject?);
        }
        let mut placements = Vec::new();
        let mut statement = self.conn.prepare(
            "SELECT host, generation FROM role_placements WHERE role = ?1 AND subject = ?2",
        )?;
        for subject in subjects {
            if let Some(placement) = statement
                .query_row(params![role, subject], |r| {
                    Ok(
                        json!({"subject": subject, "host": shown_host(&r.get::<_, String>(0)?),
                    "generation": r.get::<_, i64>(1)?}),
                    )
                })
                .optional()?
            {
                placements.push(placement);
            }
        }
        let active = active_ids.into_iter().map(|id| {
            let row = self.activation(id)?;
            Ok(json!({"activation": id, "subject": row.subject, "machines": self.activation_machines(&row)?}))
        }).collect::<Result<Vec<_>, StoreError>>()?;
        let mut value = json!({"placements": placements, "active": active});
        self.add_new_work_hosts(role, &mut value)?;
        Ok(value)
    }

    /// Where `role`'s new work goes, alone: `{role, default_host}`, with
    /// `hosts` too for a role with a list.
    pub fn role_new_work(&self, role: &str) -> Result<Value, StoreError> {
        let mut value = json!({"role": role});
        self.add_new_work_hosts(role, &mut value)?;
        Ok(value)
    }

    /// Where `role`'s new work goes: `default_host`, or for a role with a list
    /// a null one and the list as `hosts`, since no one machine is its default.
    fn add_new_work_hosts(&self, role: &str, value: &mut Value) -> Result<(), StoreError> {
        match self.routing.role_lists.get(role) {
            Some(list) => {
                value["default_host"] = Value::Null;
                value["hosts"] = list.iter().map(|host| shown_host(host)).collect();
            }
            None => value["default_host"] = json!(shown_host(&self.role_default_host(role)?)),
        }
        Ok(())
    }

    /// Recent jobs, bounded in SQL; explicit helper placements win over the
    /// parent's immutable route. A default is never an execution route.
    pub fn machine_jobs(&self, limit: u32) -> Result<Vec<Value>, StoreError> {
        let ids = self
            .conn
            .prepare("SELECT id FROM jobs ORDER BY id DESC LIMIT ?1")?
            .query_map([limit.min(1000)], |r| r.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        ids.into_iter()
            .map(|id| {
                self.machine_job(id)?
                    .ok_or(StoreError::Activation(format!("no job {id}")))
            })
            .collect()
    }

    pub fn machine_job(&self, id: i64) -> Result<Option<Value>, StoreError> {
        let row = self.conn.query_row(
            "SELECT jobs.kind, jobs.state, jobs.handle,
                COALESCE(jobs.slot_host, jobs.host, runs.host, role_routes.host),
                role_routes.generation, jobs.parent, runs.ticket_id,
                COALESCE(activations.role, jobs.caller)
             FROM jobs LEFT JOIN runs ON runs.id = jobs.run_id
             LEFT JOIN activations ON activations.id = jobs.parent
             LEFT JOIN role_routes ON role_routes.activation = jobs.parent
                 AND jobs.slot_host IS NULL AND jobs.host IS NULL AND runs.host IS NULL
             WHERE jobs.id = ?1", [id], |r| {
                let kind: String = r.get(0)?;
                let state: Option<String> = r.get(1)?;
                let handle: Option<String> = r.get(2)?;
                let host: Option<String> = r.get(3)?;
                let actual = handle.as_ref().and(host.as_ref()).map(|h| shown_host(h));
                Ok((json!({"job": id, "kind": kind, "state": state, "blocking_reason": null,
                    "status": state.as_deref().unwrap_or(if handle.is_some() { "running" } else { "starting" }),
                    "selected_host": host.as_ref().map(|h| shown_host(h)), "actual_host": actual,
                    "generation": r.get::<_, Option<i64>>(4)?, "activation": r.get::<_, Option<i64>>(5)?,
                    "ticket": r.get::<_, Option<i64>>(6)?, "role": r.get::<_, Option<String>>(7)?}), host))
            }).optional()?;
        let Some((mut value, host)) = row else {
            return Ok(None);
        };
        if value["status"] == "running"
            && let Some(host) = host
            && host != self.routing.role_host
            && !self.host_connected(&host)?
        {
            value["status"] = json!("unknown");
            value["blocking_reason"] = json!("machine unreachable; session state unknown");
        }
        Ok(Some(value))
    }

    /// Session logs use the job key, never today's role default.
    pub fn session_machines(&self, job: &str) -> Result<Value, StoreError> {
        // The session projection must not restore metadata removed by
        // session_read::as_a_job_reads, including in the CLI's text output.
        if matches!(
            self.session_reader()?,
            super::session_read::SessionReader::Job { .. }
        ) {
            return Ok(json!({"selected_host": null, "actual_host": null,
                "generation": null, "actual_generation": null, "account_label": null,
                "state": null, "blocking_reason": null, "delivery_state": null,
                "deliveries": [], "last_seen": null}));
        }
        let id = self
            .conn
            .query_row("SELECT id FROM activations WHERE key = ?1", [job], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?;
        match id {
            Some(id) => self.activation_machines(&self.activation(id)?),
            None => {
                let id = self
                    .conn
                    .query_row("SELECT id FROM jobs WHERE key = ?1", [job], |r| {
                        r.get::<_, i64>(0)
                    })
                    .optional()?;
                let job = id
                    .map(|id| self.machine_job(id))
                    .transpose()?
                    .flatten()
                    .unwrap_or(Value::Null);
                Ok(
                    json!({"actual_host": job["actual_host"], "selected_host": job["selected_host"],
                    "generation": job["generation"], "actual_generation": if job["actual_host"].is_null() { Value::Null } else { job["generation"].clone() },
                    "account_label": null, "state": job["status"], "blocking_reason": job["blocking_reason"],
                    "delivery_state": null, "deliveries": [], "last_seen": null}),
                )
            }
        }
    }

    pub fn session_read(&self, run: &super::SessionRun) -> Result<Value, StoreError> {
        let mut value = serde_json::to_value(run)?;
        value["machines"] = self.session_machines(&run.job)?;
        Ok(value)
    }

    /// Enumerate current work through the partial running and role-queued indexes.
    fn role_active_ids(&self, role: Option<&str>) -> Result<Vec<i64>, StoreError> {
        let mut ids = self.conn.prepare(
            "SELECT id FROM activations INDEXED BY activations_running WHERE state = 'running' AND (?1 IS NULL OR role = ?1)"
        )?.query_map([role], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()?;
        let roles = match role {
            Some(role) => vec![role.to_owned()],
            None => self
                .conn
                .prepare("SELECT role FROM role_defaults")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?,
        };
        let mut queued = self.conn.prepare(
            "SELECT id FROM activations INDEXED BY activations_role_queued WHERE role = ?1 AND state = 'queued'"
        )?;
        for role in roles {
            ids.extend(
                queued
                    .query_map([role], |r| r.get::<_, i64>(0))?
                    .collect::<Result<Vec<_>, _>>()?,
            );
        }
        ids.sort_unstable();
        Ok(ids)
    }

    /// How many role sessions run on `host`, by the route each was started
    /// on. One whose machine is unreachable or whose stop is unconfirmed
    /// counts; queued work and a session's helpers do not.
    pub fn role_sessions_on(&self, host: &str) -> Result<u32, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM activations INDEXED BY activations_running
             LEFT JOIN role_routes ON role_routes.activation = activations.id
             LEFT JOIN activation_placements ON activation_placements.activation = activations.id
             WHERE activations.state = 'running'
               AND COALESCE(role_routes.host, activation_placements.host) = ?1",
            [host],
            |row| row.get(0),
        )?)
    }

    /// How many subjects of any role wait to start on `host`, where they are
    /// placed, and have nothing running: each will take a session there.
    pub fn role_sessions_due_on(&self, host: &str) -> Result<u32, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM (
                 SELECT DISTINCT a.role, a.subject_kind, a.subject_id
                 FROM activations a JOIN activation_placements p ON p.activation = a.id
                 WHERE a.state = 'queued' AND p.host = ?1
                   AND NOT EXISTS (SELECT 1 FROM activations r
                                   WHERE r.state = 'running' AND r.role = a.role
                                     AND r.subject_kind = a.subject_kind
                                     AND r.subject_id IS a.subject_id))",
            [host],
            |row| row.get(0),
        )?)
    }

    /// Human session routes omit all machine words for job readers.
    pub fn session_machine_words(&self, job: &str) -> Result<String, StoreError> {
        if matches!(
            self.session_reader()?,
            super::session_read::SessionReader::Job { .. }
        ) {
            return Ok(String::new());
        }
        let value = self.session_machines(job)?;
        Ok(format!(
            "; selected {}; actual {}; {}",
            value["selected_host"].as_str().unwrap_or("unknown"),
            value["actual_host"].as_str().unwrap_or("unknown"),
            value["state"].as_str().unwrap_or("unknown")
        ))
    }

    /// Open roles and helpers, bounded by active work rather than history.
    pub fn role_machine_members(&self, host: &str) -> Result<Value, StoreError> {
        let mut ids = Vec::new();
        for id in self.role_active_ids(None)? {
            let selected: Option<String> = self
                .conn
                .query_row(
                    "SELECT COALESCE(r.host, p.host) FROM activation_placements p
                 LEFT JOIN role_routes r ON r.activation = p.activation WHERE p.activation = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            if selected.as_deref() == Some(host) {
                ids.push(id);
            }
        }
        let roles = ids.into_iter().map(|id| {
            let row = self.activation(id)?;
            Ok(json!({"role": row.role, "activation": id, "subject": row.subject, "machines": self.activation_machines(&row)?}))
        }).collect::<Result<Vec<_>, StoreError>>()?;
        let ids = self.conn.prepare(
            "SELECT j.id FROM jobs j LEFT JOIN role_routes r ON r.activation = j.parent
             WHERE j.kind = 'helper' AND j.state IS NULL AND COALESCE(j.slot_host, j.host, r.host) = ?1 ORDER BY j.id"
        )?.query_map([host], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()?;
        let helpers = ids
            .into_iter()
            .map(|id| self.machine_job(id))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({"roles": roles, "helpers": helpers}))
    }

    /// Everything that still ties one role to one machine: its default, or its
    /// place in the role's list (a role with a list has no default), its queued and running sessions, open helpers, threads placed there (idle
    /// ones too), moves to or from it and jobs lost there.
    pub fn role_work_on(&self, role: &str, host: &str) -> Result<Value, StoreError> {
        let mut sessions = Vec::new();
        for id in self.role_active_ids(Some(role))? {
            let selected: Option<String> = self.conn.query_row(
                "SELECT COALESCE(r.host, p.host) FROM activations a
                 LEFT JOIN role_routes r ON r.activation = a.id
                 LEFT JOIN activation_placements p ON p.activation = a.id WHERE a.id = ?1",
                [id],
                |r| r.get(0),
            )?;
            if selected.as_deref() == Some(host) {
                let row = self.activation(id)?;
                sessions
                    .push(json!({"activation": id, "subject": row.subject, "state": row.state}));
            }
        }
        let helpers = self
            .conn
            .prepare(
                "SELECT j.id FROM jobs j LEFT JOIN activations a ON a.id = j.parent
             LEFT JOIN role_routes r ON r.activation = j.parent
             LEFT JOIN activation_placements p ON p.activation = j.parent
             WHERE j.kind = 'helper' AND j.state IS NULL AND COALESCE(a.role, j.caller) = ?1
             AND COALESCE(j.slot_host, j.host, r.host, p.host) = ?2 ORDER BY j.id",
            )?
            .query_map([role, host], |r| r.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let named = |sql: &str| -> Result<Vec<String>, StoreError> {
            Ok(self
                .conn
                .prepare(sql)?
                .query_map([role, host], |r| r.get(0))?
                .collect::<Result<Vec<_>, _>>()?)
        };
        let threads = named(
            "SELECT subject FROM role_placements WHERE role = ?1 AND host = ?2 ORDER BY subject",
        )?;
        let moves = named(
            "SELECT subject FROM role_moves INDEXED BY role_moves_pending
             WHERE role = ?1 AND state = 'pending' AND (from_host = ?2 OR to_host = ?2)
             ORDER BY subject",
        )?;
        let lost = named(
            "SELECT l.key FROM role_lost_jobs l JOIN role_moves m ON m.id = l.move
             WHERE l.reconciled_at IS NULL AND m.role = ?1 AND m.from_host = ?2 ORDER BY l.key",
        )?;
        let (default, listed) = match self.routing.role_lists.get(role) {
            Some(list) => (false, list.iter().any(|listed| listed == host)),
            None => (self.role_default_host(role)? == host, false),
        };
        Ok(
            json!({"default": default, "listed": listed, "sessions": sessions,
            "helpers": helpers, "threads": threads, "moves": moves, "lost": lost}),
        )
    }

    pub fn role_host_hold(&self, host: &str) -> Result<Value, StoreError> {
        let (failures, held) = self
            .conn
            .query_row(
                "SELECT failures, held FROM activation_hosts WHERE host = ?1",
                [host],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?
            .unwrap_or((0, false));
        Ok(json!({"failures": failures, "held": held,
            "remedy": held.then(|| format!("yard activation resume --host {}", shown_host(host)))}))
    }

    /// Placements for one thread, without treating the whole Direct conversation
    /// as a placement. Roles with no override still show their default.
    pub fn thread_machines(&self, roles: &[&str], root: i64) -> Result<Value, StoreError> {
        let subject = format!("topic:{root}");
        let mut values = Vec::new();
        for role in roles {
            let placement = self
                .conn
                .query_row(
                    "SELECT host, generation FROM role_placements WHERE role = ?1 AND subject = ?2",
                    params![role, subject],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()?;
            // New work of a role with a list has no machine until it starts.
            let selected = match &placement {
                Some(placement) => Some(placement.0.clone()),
                None if self.routing.role_lists.contains_key(*role) => None,
                None => Some(self.role_default_host(role)?),
            };
            let subject_ids = self.conn.prepare(
                "SELECT id FROM activations WHERE role = ?1 AND state IN ('queued', 'running')
                 AND subject_kind IN ('topic', 'post')
                 AND CAST(subject_id AS INTEGER) IN (SELECT id FROM posts WHERE id = ?2 OR topic = ?2)
                 ORDER BY id"
            )?.query_map(params![role, root], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()?;
            let sessions = subject_ids
                .into_iter()
                .map(|id| {
                    let row = self.activation(id)?;
                    Ok(json!({"activation": id, "machines": self.activation_machines(&row)?}))
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
            let mut value = json!({"role": role,
                "saved_override": placement.as_ref().map(|p| shown_host(&p.0)),
                "selected_host": selected.as_deref().map(shown_host), "generation": placement.map(|p| p.1),
                "sessions": sessions});
            self.add_new_work_hosts(role, &mut value)?;
            values.push(value);
        }
        Ok(json!(values))
    }
}
