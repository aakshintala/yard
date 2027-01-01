//! Stand-up figures for activations that added nothing (roles.md, section 4).
//! Reads the activation's recorded writes and the wakes that started it.

use std::collections::BTreeMap;

use rusqlite::params;

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

const DAY: i64 = 24 * 60 * 60 * 1000;

// A pass counts even if the activation wrote before declaring it. A ticket's
// creation is on tickets; later changes are on ticket_actions.
const EMPTY: &str = "(a.pass_post IS NOT NULL OR NOT (
    EXISTS (SELECT 1 FROM writes w WHERE w.activation = a.id
        AND w.kind IN ('post', 'decision', 'journal', 'commitment'))
    OR EXISTS (SELECT 1 FROM tickets t WHERE t.activation = a.id)
    OR EXISTS (SELECT 1 FROM ticket_actions ta WHERE ta.activation = a.id)))";

impl Store {
    /// Add-nothing counts, costs and their most expensive recorded starters.
    pub(super) fn standup_empty_figures(&self, now: Timestamp) -> Result<String, StoreError> {
        let mut by_role: BTreeMap<String, (u64, f64, u64)> = BTreeMap::new();
        let mut starters: BTreeMap<String, (u64, f64, u64)> = BTreeMap::new();
        let mut statement = self.conn.prepare(&format!(
            "SELECT a.role, a.subject_kind, a.subject_id, a.cost_usd,
                    coalesce(a.cost_per_session, 0) = 1 AND a.resumed = 1, a.resumes
             FROM activations a WHERE a.state = 'ended' AND a.ended_at >= ?1
             AND a.ended_at < ?2 AND {EMPTY} ORDER BY a.ended_at, a.id"
        ))?;
        let rows = statement.query_map(params![now.0 - DAY, now.0], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<f64>>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, Option<i64>>(5)?,
            ))
        })?;
        for row in rows {
            let (role, kind, subject, cost, cumulative, resumes) = row?;
            let cost = match (cost, cumulative) {
                (Some(value), true) => Some(value - self.cost_before(resumes)?),
                (cost, _) => cost,
            };
            add(by_role.entry(role.clone()).or_default(), cost, 1.0);
            let subject = subject.unwrap_or_default();
            let names = match kind.as_str() {
                "topic" => vec![format!("thread P-{subject}")],
                "post" => self
                    .conn
                    .query_row("SELECT sender FROM posts WHERE id = ?1", [&subject], |r| {
                        r.get::<_, String>(0)
                    })
                    .ok()
                    .map(|sender| vec![format!("posting role {sender}")])
                    .unwrap_or_default(),
                "due" => self
                    .empty_commitments(&role, &subject)?
                    .into_iter()
                    .map(|id| format!("commitment C-{id}"))
                    .collect(),
                _ => Vec::new(),
            };
            let share = 1.0 / names.len().max(1) as f64;
            for name in names {
                add(starters.entry(name).or_default(), cost, share);
            }
        }
        let mut text = String::from("## Sessions that added nothing, the last 24 hours\n");
        if by_role.is_empty() {
            text.push_str("None.\n");
        }
        for (role, (count, cost, missing)) in by_role {
            text += &format!(
                "- {role}: {count} sessions, ${cost:.2}{}\n",
                missing_cost(missing)
            );
        }
        let mut top: Vec<_> = starters.into_iter().collect();
        top.sort_by(|a, b| b.1.1.total_cmp(&a.1.1).then_with(|| a.0.cmp(&b.0)));
        text.push_str("Top starters by cost:\n");
        if top.is_empty() {
            text.push_str("None.\n");
        }
        for (name, (count, cost, missing)) in top.into_iter().take(5) {
            text += &format!(
                "- {name}: {count} sessions, ${cost:.2}{}\n",
                missing_cost(missing)
            );
        }
        text.push_str("Commitments with three consecutive fires that added nothing:\n");
        let mut commitments = self.conn.prepare(
            "SELECT id, role FROM commitments WHERE state IN ('open', 'fired') AND fires >= 3 ORDER BY id"
        )?;
        let entries = commitments.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut found = false;
        for entry in entries {
            let (id, role) = entry?;
            let mut runs = self.conn.prepare(&format!(
                "SELECT {EMPTY}, a.subject_id FROM activations a WHERE a.role = ?1 AND a.state = 'ended'
                 AND a.subject_kind = 'due' AND (a.subject_id = CAST(?2 AS TEXT)
                    OR a.subject_id IN (SELECT 'R-' || batch FROM reminder_batch_members WHERE commitment = ?2)
                    OR a.subject_id IN (SELECT 'S-' || batch FROM role_batch_members
                       WHERE launched = 1 AND kind = 'reminder' AND item = ?2)
                    OR EXISTS (SELECT 1 FROM posts p WHERE p.id IN (
                       SELECT CAST(substr(a.subject_id, 3) AS INTEGER)
                       WHERE a.subject_id = 'F-' || CAST(substr(a.subject_id, 3) AS INTEGER)
                       UNION ALL SELECT item FROM role_batch_members
                       WHERE 'S-' || batch = a.subject_id AND launched = 1 AND kind = 'fire')
                       AND p.body LIKE '%\n\nC-' || ?2 || ': %'))
                 ORDER BY a.ended_at DESC, a.id DESC LIMIT 3"
            ))?;
            let runs = runs
                .query_map(params![role, id], |r| {
                    Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut values = Vec::new();
            for (empty, subject) in runs {
                let fires: i64 = self.conn.query_row(
                    "SELECT count(*) FROM role_batch_members m JOIN posts p ON p.id = m.item
                     WHERE 'S-' || m.batch = ?1 AND m.kind = 'fire' AND m.launched = 1
                     AND p.body LIKE '%\n\nC-' || ?2 || ': %'",
                    params![subject, id],
                    |r| r.get(0),
                )?;
                for _ in 0..fires.clamp(1, 3) {
                    values.push(empty);
                }
            }
            if values.len() >= 3 && values.iter().take(3).all(|one| *one) {
                found = true;
                text += &format!("- C-{id} ({role})\n");
            }
        }
        if !found {
            text.push_str("None.\n");
        }
        Ok(text)
    }

    fn empty_commitments(&self, role: &str, subject: &str) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id FROM commitments c WHERE c.role = ?1 AND (
             CAST(c.id AS TEXT) = ?2 OR c.id IN
                (SELECT commitment FROM reminder_batch_members WHERE 'R-' || batch = ?2)
             OR c.id IN (SELECT item FROM role_batch_members
                WHERE 'S-' || batch = ?2 AND launched = 1 AND kind = 'reminder')
             OR EXISTS (SELECT 1 FROM posts p WHERE p.id IN (
                SELECT CAST(substr(?2, 3) AS INTEGER)
                WHERE ?2 = 'F-' || CAST(substr(?2, 3) AS INTEGER)
                UNION ALL SELECT item FROM role_batch_members
                WHERE 'S-' || batch = ?2 AND launched = 1 AND kind = 'fire')
                AND p.body LIKE '%\n\nC-' || c.id || ': %')) ORDER BY c.id",
        )?;
        Ok(stmt
            .query_map(params![role, subject], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }
}

fn add(value: &mut (u64, f64, u64), cost: Option<f64>, share: f64) {
    value.0 += 1;
    if let Some(cost) = cost {
        value.1 += cost * share;
    } else {
        value.2 += 1;
    }
}

fn missing_cost(missing: u64) -> String {
    if missing == 0 {
        String::new()
    } else {
        format!(" ({missing} costs missing)")
    }
}
