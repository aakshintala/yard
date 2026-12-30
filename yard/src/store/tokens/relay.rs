//! Remote role grants: a token is useful only through its installed relay
//! route, never as a direct socket or network credential. Lifecycle routing
//! installs these grants; placement remains disabled until the rollout gates.

use super::*;
use crate::config::{Config, Enforce};
use crate::worker::protocol::RelayRoute;

impl Store {
    /// Stop revokes relay credentials immediately, before process death is
    /// acknowledged. Kept helpers retain their independently job-bound grant.
    pub(crate) fn revoke_activation_relay_tokens(&self, activation: i64) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "UPDATE tokens SET revoked_at = ?2, revoked_by = ?3
             WHERE activation_id = ?1 AND revoked_at IS NULL
               AND json_type(scope, '$.relay') IS NOT NULL RETURNING {COLUMNS}"
        ))?;
        let revoked: Vec<Token> = statement
            .query_map(params![activation, self.now().0, YARDD], token_from)?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for token in revoked {
            audit(
                &self.conn,
                YARDD,
                "token.revoke",
                &subject(&token),
                self.now(),
            )?;
        }
        Ok(())
    }

    /// Issue a short-lived activation or plain-helper grant. Helpers retain
    /// their own key and token; kept helpers do not die with their parent.
    /// The caller must have already stored the immutable activation route.
    #[allow(dead_code)] // Installed by remote lifecycle, not by local launches.
    pub(crate) fn issue_relay_token(
        &self,
        config: &Config,
        route: &RelayRoute,
        hash: &str,
        expires_at: Timestamp,
    ) -> Result<Token, StoreError> {
        let tx = self.transaction()?;
        if config.identity.enforce != Enforce::On
            || expires_at.0 <= self.now().0
            || !self.relay_route_lives(config, route)?
        {
            return Err(StoreError::Activation(
                "relay requires identity enforcement and a live, unchanged role route".into(),
            ));
        }
        let activation = self.activation(route.activation)?;
        let helper = route.key != activation.job_key();
        let (identity, parent) = if helper {
            let kept: bool = tx.query_row(
                "SELECT keep FROM jobs WHERE key = ?1 AND parent = ?2 AND kind = 'helper' AND ended_at IS NULL",
                params![route.key, route.activation], |row| row.get(0),
            )?;
            (
                format!("helper:{}", route.key),
                (!kept).then_some(route.activation),
            )
        } else {
            (format!("role:{}", route.role), Some(route.activation))
        };
        let mut token = self.insert_token(
            &tx,
            &NewToken {
                identity,
                hash: hash.into(),
                scope: serde_json::json!({"relay": route, "job": route.key}),
                bind_uid: Some(route.uid),
                ticket: None,
                claim_gen: None,
                expires_at: Some(expires_at),
            },
            None,
        )?;
        tx.execute(
            "UPDATE tokens SET activation_id = ?2 WHERE id = ?1",
            params![token.id, parent],
        )?;
        audit(&tx, YARDD, "token.issue", &subject(&token), self.now())?;
        tx.commit()?;
        // Return the binding too, not the pre-update row.
        token.activation_id = parent;
        Ok(token)
    }

    /// Check persisted placement, immutable route, current administrator
    /// mapping and the actual job's lifetime. A remote uid is an assertion
    /// only: the authenticated worker and account runner must attest it.
    pub(crate) fn relay_route_lives(
        &self,
        config: &Config,
        route: &RelayRoute,
    ) -> Result<bool, StoreError> {
        if !self.relay_route_matches(config, route)? {
            return Ok(false);
        }
        let activation = self.activation(route.activation)?;
        if route.key == activation.job_key() {
            return Ok(activation.state == super::super::ActivationState::Running
                && activation.stop_requested_at.is_none());
        }
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE key = ?1 AND parent = ?2 AND kind = 'helper'
             AND ended_at IS NULL AND (keep OR EXISTS(SELECT 1 FROM activations WHERE id = ?2 AND state = 'running' AND stop_requested_at IS NULL)))",
            params![route.key, route.activation], |r| r.get(0),
        )?)
    }

    /// Route attestation without job liveness, solely for slot-free cleanup
    /// after a stop or helper exit. Moves and account remapping still fence it.
    pub(crate) fn relay_route_matches(
        &self,
        config: &Config,
        route: &RelayRoute,
    ) -> Result<bool, StoreError> {
        let Some(saved) = self.role_route(route.activation)? else {
            return Ok(false);
        };
        let activation = self.activation(route.activation)?;
        let role = config.role(&route.role);
        let runner = role
            .runner_socket()
            .map(|p| p.to_string_lossy().into_owned());
        let revision = serde_json::to_string(&(&role.account, &runner))?;
        if config.grants(&route.role).is_none()
            || activation.role != route.role
            || saved.placement.host != route.host
            || saved.placement.generation != route.generation
            || saved.account.as_deref() != Some(&route.account)
            || saved.runner.as_deref() != Some(&route.runner)
            || saved.mapping_revision != route.mapping_revision
            || revision != route.mapping_revision
            || role.account.as_deref() != Some(&route.account)
            || runner.as_deref() != Some(&route.runner)
        {
            return Ok(false);
        }
        // A move fences the old generation even for a kept helper.
        if let Some(subject) = self.placement_subject(activation.subject()?)? {
            let current: Option<(String, i64)> = self
                .conn
                .query_row(
                    "SELECT host, generation FROM role_placements WHERE role = ?1 AND subject = ?2",
                    params![route.role, subject],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if current != Some((route.host.clone(), route.generation)) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
