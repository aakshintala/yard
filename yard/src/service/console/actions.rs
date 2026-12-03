//! The console's action buttons (`docs/design/console-api.md`, ticket 7):
//! pause, resume, stop-lane, restart-role and restart-workers. Each is a
//! one-use write, and each press that takes effect writes one `action` post
//! from `owner` to `all` in the press's transaction.

use serde::Deserialize;
use serde_json::{Value, json};

use super::passkey::Admitted;
use super::writes::Refusal;
use super::{Answer, Console};
use crate::conductor::ParkReason;
use crate::store::{Store, StoreError, TicketState};
use crate::types::TicketId;
use crate::worker::protocol::Message;

/// The paths under `/api/actions/` that are buttons.
pub const ACTIONS: [&str; 5] = [
    "pause",
    "resume",
    "stop-lane",
    "restart-role",
    "restart-workers",
];

/// The name a press is recorded under in `launching.paused_by`.
const OWNER: &str = "owner";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pause {
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    #[serde(default)]
    confirm: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopLane {
    ticket: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestartRole {
    role: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

/// What a press changes outside the store, once its transaction commits:
/// a failed commit rolls the challenge back, and the press must not have
/// run.
enum Effect {
    Pause(Option<String>),
    Resume,
    Stop(TicketId),
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Refusal> {
    serde_json::from_value(value)
        .map_err(|error| Refusal::new(400, format!("the body is not the JSON asked for: {error}")))
}

impl Console {
    /// Answer a press of the button `action`, one of [`ACTIONS`], past
    /// [`Console::admit`].
    pub(super) fn action(
        &self,
        action: &str,
        by: &Admitted,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Answer {
        let json = content_type
            .and_then(|value| value.split(';').next())
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"));
        if !json {
            return Refusal::new(415, "send the body as Content-Type: application/json").answer();
        }
        let bad = |error: String| {
            Refusal::new(400, format!("the body is not the JSON asked for: {error}")).answer()
        };
        let value = match serde_json::from_slice::<Value>(body) {
            Ok(value) if value.is_object() => value,
            Ok(_) => return bad("it must be an object".into()),
            Err(error) => return bad(error.to_string()),
        };
        // A 409 is the answer, but the challenge is spent all the same. The
        // lock is held from the check to the change.
        let mut refused = None;
        let mut effect = None;
        let mut state = self.shared.lock();
        let done = Store::open_configured(&self.config, self.clock.clone())
            .map_err(Refusal::from)
            .and_then(|store| {
                by.run(&store, || {
                    let mut refuse = |refusal: Refusal| {
                        refused = Some(refusal);
                        Ok((Value::Null, None))
                    };
                    match action {
                        "pause" => {
                            let Pause { reason } = parse(value)?;
                            let reason = super::super::pause_reason(reason.as_deref())
                                .map_err(|why| Refusal::new(400, why))?;
                            let line = match &reason {
                                Some(reason) => format!("Paused launching: {reason}"),
                                None => "Paused launching".to_string(),
                            };
                            let post = store.action_post(None, &line)?;
                            effect = Some(Effect::Pause(reason));
                            Ok((
                                json!({ "ok": true, "text": "Launching paused" }),
                                Some(post.id),
                            ))
                        }
                        "resume" => {
                            let Resume { confirm } = parse(value)?;
                            let mut reasons = Vec::new();
                            if state.paused
                                && let Some(reason) = &state.pause_reason
                            {
                                reasons.push(format!("Launching was paused: {reason}"));
                            }
                            for repo in &state.red {
                                reasons.push(format!("The base branch of {repo} is red"));
                            }
                            if !confirm && !reasons.is_empty() {
                                return refuse(Refusal::confirm(reasons));
                            }
                            let post = store.action_post(None, "Resumed launching")?;
                            effect = Some(Effect::Resume);
                            Ok((
                                json!({ "ok": true, "text": "Launching resumed" }),
                                Some(post.id),
                            ))
                        }
                        "stop-lane" => {
                            let StopLane { ticket } = parse(value)?;
                            let unknown = || Refusal::new(404, format!("{ticket} does not exist"));
                            let id: TicketId = ticket.parse().map_err(|_| unknown())?;
                            let found = match store.ticket(id) {
                                Err(StoreError::NoTicket(_)) => return Err(unknown()),
                                found => found?,
                            };
                            if found.state == TicketState::Closed {
                                return refuse(Refusal::new(409, format!("{id} is closed")));
                            }
                            if !store.is_claimed(id)? {
                                return refuse(Refusal::new(409, format!("{id} is not running")));
                            }
                            if store.parks()?.iter().any(|park| park.ticket == id) {
                                return refuse(Refusal::new(
                                    409,
                                    format!("{id} is already parked"),
                                ));
                            }
                            crate::dispatcher::park_here(
                                &store,
                                id,
                                ParkReason::Stopped,
                                "the owner pressed Stop on the console".to_string(),
                            )?;
                            let post = store.action_post(Some(id), &format!("Stopped {id}"))?;
                            effect = Some(Effect::Stop(id));
                            let text = format!("Stopped {id}; it is parked");
                            Ok((json!({ "ok": true, "text": text }), Some(post.id)))
                        }
                        "restart-role" => {
                            let RestartRole { role } = parse(value)?;
                            if !self.config.role_names().contains(&role.as_str()) {
                                return Err(Refusal::new(404, format!("no role is named {role}")));
                            }
                            // debt: no role activation runs through yardd's
                            // job runner until roles.md R5's runner; then this
                            // cancels the role's running one. Upgrade with R5.
                            refuse(Refusal::new(409, format!("{role} has nothing running")))
                        }
                        "restart-workers" => {
                            let Empty {} = parse(value)?;
                            let (restarted, down) = self.restart_workers();
                            let mut text = match restarted.is_empty() {
                                true => "No worker is connected".to_string(),
                                false => {
                                    format!("Restarted the workers on {}", restarted.join(", "))
                                }
                            };
                            if !restarted.is_empty() && !down.is_empty() {
                                text += &format!("; not connected: {}", down.join(", "));
                            } else if !down.is_empty() {
                                text += &format!(": {}", down.join(", "));
                            }
                            // Only a press that restarted something is a post.
                            let post = match restarted.is_empty() {
                                true => None,
                                false => Some(store.action_post(None, &text)?.id),
                            };
                            Ok((json!({ "ok": true, "text": text }), post))
                        }
                        _ => Err(Refusal::new(404, format!("no action is named {action}"))),
                    }
                })
            });
        let stop = match (&done, effect) {
            (Ok(_), Some(Effect::Pause(reason))) => {
                state.paused = true;
                state.pause_reason = reason;
                state.paused_by = Some(OWNER.to_string());
                None
            }
            (Ok(_), Some(Effect::Resume)) => {
                state.paused = false;
                state.pause_reason = None;
                state.paused_by = None;
                None
            }
            (Ok(_), Some(Effect::Stop(id))) => Some(id),
            _ => None,
        };
        drop(state);
        // The park is recorded; now cancel the ticket's job through the job
        // runner. A stop that fails is retried by the dispatcher's tick.
        if let Some(id) = stop
            && let Err(error) = self.lanes.stop_jobs(id, None, &self.shared)
        {
            eprintln!("yardd: console stop-lane {id}: {error}");
        }
        match (refused, done) {
            (Some(refusal), Ok(_)) => refusal.answer(),
            (_, Ok(value)) => Answer::json(200, &value),
            (_, Err(refusal)) => refusal.answer(),
        }
    }

    /// Send `restart` to the worker of every host that runs one, in config
    /// order: the hosts it reached, and those not connected. The worker
    /// re-execs itself; its jobs outlive it (worker.md, section 5).
    pub(super) fn restart_workers(&self) -> (Vec<String>, Vec<String>) {
        let (mut restarted, mut down) = (Vec::new(), Vec::new());
        let workers = self.shared.workers.clone();
        for (name, host) in &self.config.hosts {
            if host.worker_token.is_none() {
                continue;
            }
            match workers.get(name).map(|c| c.send(&Message::Restart)) {
                Some(Ok(())) => restarted.push(name.clone()),
                _ => down.push(name.clone()),
            }
        }
        (restarted, down)
    }
}
