//! The role reads of the console API: `GET /api/roles`,
//! `GET /api/roles/{name}` and `GET /api/roles/{name}/activations`
//! (`docs/design/console-api.md`). A role's
//! threads with the owner are `GET /api/topics?state=any&role=<name>`, so
//! the sheet does not repeat them.

use serde_json::{Value, json};

use super::tickets::start_of_day;
use crate::store::{CommitmentState, Post, PostKind, RoleStatus, Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// The kinds a role sheet lists.
const SHEET_KINDS: [PostKind; 2] = [PostKind::Decision, PostKind::Alert];

fn head(name: &str, status: Option<&RoleStatus>) -> Value {
    json!({
        "name": name,
        "doing": status.map(|status| &status.doing),
        "since": status.map(|status| status.since.0),
    })
}

/// `GET /api/roles`: `roles` are the config's role names; `callers` are the
/// identities that run `yard job run` and are no role (`owner`, t-1211), whose
/// jobs are read at `/api/roles/owner/activations`.
pub(crate) fn list(store: &Store, roles: &[&str]) -> Result<Value, StoreError> {
    let roles = roles
        .iter()
        .map(|name| {
            let mut value = head(name, store.role_status(name)?.as_ref());
            value["machines"] = store.role_machines(name)?;
            Ok(value)
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    let owner = crate::service::actor::OWNER_IDENTITY;
    Ok(json!({ "roles": roles, "callers": [head(owner, None)] }))
}

/// `GET /api/roles/{name}`; `None` for a name not in `roles`. `jobs` are
/// the roles yard runs as jobs: any other has no state.
pub(crate) fn one(
    store: &Store,
    roles: &[&str],
    jobs: &[&str],
    name: &str,
) -> Result<Option<Value>, StoreError> {
    // One snapshot, so the state agrees with the running jobs and the count.
    store.reading(|| snapshot(store, roles, jobs, name))
}

fn snapshot(
    store: &Store,
    roles: &[&str],
    jobs: &[&str],
    name: &str,
) -> Result<Option<Value>, StoreError> {
    if !roles.contains(&name) {
        return Ok(None);
    }
    let status = store.role_status(name)?;
    let today = start_of_day(store);
    let posts = store
        .posts_from(name, today, &SHEET_KINDS)?
        .iter()
        .map(|post| sheet_post(store, post))
        .collect::<Result<Vec<_>, _>>()?;
    let mut value = head(name, status.as_ref());
    value["machines"] = store.role_machines(name)?;
    if let Value::Object(map) = &mut value {
        let waiting = status.map(|status| status.waiting).unwrap_or_default();
        map.insert("waiting".to_string(), json!(waiting));
        let now = jobs.contains(&name).then(|| store.role_jobs(name));
        let now = now.transpose()?;
        map.insert("state".to_string(), json!(now.map(|now| now.state)));
        map.insert("cause".to_string(), json!(now.and_then(|now| now.cause)));
        let idle_since = now.and_then(|now| now.idle_since).map(|at| at.0);
        map.insert("idle_since".to_string(), json!(idle_since));
        map.insert("running".to_string(), json!(store.running_jobs(name)?));
        map.insert("queued".to_string(), json!(store.queued_jobs(name)?));
        map.insert("posts".to_string(), json!(posts));
        map.insert("lessons".to_string(), lessons(store, name)?);
        let week = Timestamp(store.now().0 - WEEK_MS);
        let changed = store.lessons_changed_since(name, week)?;
        map.insert("lessons_changed_7d".to_string(), json!(changed));
        map.insert("commitments".to_string(), commitments(store, name)?);
        map.insert("repo_decisions".to_string(), repo_decisions(store, name)?);
    }
    Ok(Some(value))
}

const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// `GET /api/roles/{name}/activations?days=<n>` (`docs/design/roles.md`,
/// section 6): per day in the owner's time zone, newest first, the role's activations and their
/// usage beside the long session's recorded day, then each activation
/// queued or ended in those days, newest first. `None` for a name not in `roles` and
/// not the `owner` identity, whose jobs run outside any role (t-1211).
pub(crate) fn activations(
    store: &Store,
    roles: &[&str],
    name: &str,
    days: i64,
) -> Result<Option<Value>, StoreError> {
    if !roles.contains(&name) && name != crate::service::actor::OWNER_IDENTITY {
        return Ok(None);
    }
    let days = u32::try_from(days).unwrap_or(1);
    let per_day: Vec<Value> = store
        .cost_days(&[name], days)?
        .iter()
        .map(|day| {
            json!({
                "day": day.day,
                "activations": day.activations,
                "tokens_in": day.tokens_in,
                "cache_read": day.cache_read,
                "cache_write": day.cache_write,
                "tokens_out": day.tokens_out,
                "wall_ms": day.wall_ms,
                "delegated_jobs": day.delegated_jobs,
                "delegated_tokens": day.delegated_tokens,
                "delegated_missing": day.delegated_missing,
                "misses_by_role": day.misses_by_role,
                "misses_by_others": day.misses_by_others,
                "session": day.session.as_ref().map(|session| json!({
                    "tokens_in": session.tokens_in,
                    "cache_read": session.cache_read,
                    "cache_write": session.cache_write,
                    "tokens_out": session.tokens_out,
                    "wall_ms": session.wall_ms,
                    "turns": session.turns,
                })),
            })
        })
        .collect();
    let today = store.today().number;
    let since = store.day_numbered(today - (i64::from(days) - 1)).start;
    let rows: Vec<Value> = store
        .activations_queued_or_ended_since(Some(name), since)?
        .iter()
        .map(|row| {
            Ok(json!({
                "machines": store.activation_machines(row)?,
                "id": format!("A-{}", row.id),
                "subject": row.subject,
                "ticket": row.ticket.map(|ticket| ticket.to_string()),
                "end_reason": row.end_reason,
                "resumed": row.resumed,
                "started_at": row.started_at.map(|at| at.0),
                "tokens_in": row.tokens_in,
                "cache_read": row.cache_read,
                "cache_write": row.cache_write,
                "tokens_out": row.tokens_out,
                "wall_ms": row.wall_ms,
                "stable_hash": row.stable_hash.as_deref().map(|hash| &hash[..hash.len().min(8)]),
            }))
        })
        .collect::<Result<_, StoreError>>()?;
    Ok(Some(json!({ "days": per_day, "rows": rows })))
}

/// The role's live lessons, by id.
fn lessons(store: &Store, name: &str) -> Result<Value, StoreError> {
    let lessons: Vec<Value> = store
        .live_lessons(name)?
        .iter()
        .map(|lesson| {
            json!({
                "id": lesson.name(),
                "kind": lesson.kind,
                "scope": lesson.scopes,
                "text": lesson.text,
                "evidence": lesson.evidence,
                "created_at": lesson.created_at.0,
                "last_applied_at": lesson.last_applied_at.map(|at| at.0),
                "replaces": lesson.replaces.map(|id| format!("L-{id}")),
            })
        })
        .collect();
    Ok(json!(lessons))
}

/// The role's open and fired commitments, oldest first, each with its
/// fire count and the tokens of the activations its fires started.
fn commitments(store: &Store, name: &str) -> Result<Value, StoreError> {
    let live = [CommitmentState::Open, CommitmentState::Fired];
    let commitments: Vec<Value> = store
        .commitments(Some(name), &live)?
        .iter()
        .map(|commitment| {
            Ok(json!({
                "id": commitment.name(),
                "trigger": commitment.trigger,
                "text": commitment.text,
                "state": commitment.state,
                "fired_at": commitment.fired_at.map(|at| at.0),
                "repeat": commitment.repeat,
                "fires": commitment.fires,
                "tokens": store.commitment_tokens(commitment)?,
            }))
        })
        .collect::<Result<_, StoreError>>()?;
    Ok(json!(commitments))
}

/// The role's live `repo` decisions, whose document change has not
/// merged, oldest first.
fn repo_decisions(store: &Store, name: &str) -> Result<Value, StoreError> {
    let decisions: Vec<Value> = store
        .live_role_repo_decisions(name)?
        .iter()
        .map(|decision| {
            let reach = decision.post.decision.as_ref();
            json!({
                "id": format!("P-{}", decision.post.id),
                "repo": reach.and_then(|reach| reach.repo.as_deref()),
                "doc": reach.and_then(|reach| reach.doc.as_deref()),
                "doc_ticket": reach.and_then(|reach| reach.doc_ticket.map(|t| t.to_string())),
                "state": decision.state,
                "text": decision.post.body,
                "at": decision.post.at.0,
            })
        })
        .collect();
    Ok(json!(decisions))
}

/// A post as a role sheet and activity show it.
fn sheet_post(store: &Store, post: &Post) -> Result<Value, StoreError> {
    let decision = match post.kind {
        PostKind::Decision => Some(decision(store, &post.body)?),
        _ => None,
    };
    Ok(json!({
        "id": post.id,
        "at": post.at.0,
        "sender": post.sender,
        "kind": post.kind.word(),
        "ticket": post.ticket.map(|ticket| ticket.to_string()),
        "lines": post.body.lines().collect::<Vec<_>>(),
        "decision": decision,
    }))
}

/// The ticket decision a decision post names as `D-<ticket>-<n>` in its
/// body, the first one the store has. A post that names none has no id:
/// a decision with no ticket has none in the store.
fn decision(store: &Store, body: &str) -> Result<Value, StoreError> {
    for word in body.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        let Some((ticket, n)) = word
            .strip_prefix("D-")
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(ticket, n)| Some((ticket.parse().ok()?, n.parse::<i64>().ok()?)))
        else {
            continue;
        };
        let decisions = store.decisions(TicketId(ticket))?;
        if let Some(found) = decisions.iter().find(|decision| decision.n == n) {
            return Ok(json!({
                "id": found.name(),
                "ratified_by": found.ratified_by,
                "ratified_at": found.ratified_at.map(|at| at.0),
            }));
        }
    }
    Ok(json!({ "id": null, "ratified_by": null, "ratified_at": null }))
}
