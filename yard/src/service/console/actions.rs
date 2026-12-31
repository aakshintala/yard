//! The console's action buttons (`docs/design/console-api.md`, ticket 7):
//! pause, resume, stop-lane, restart-role and restart-workers. Each is a
//! one-use write, and each press that takes effect writes one `action` post
//! from `owner` to `all`: in the press's transaction, except restart-workers,
//! whose post follows its sends.

use crate::StoreConfig;
use serde::Deserialize;
use serde_json::{Value, json};

use super::passkey::Admitted;
use super::writes::Refusal;
use super::{Answer, Console, Request};
use crate::store::{OWNER, Store, StoreError, TicketState};
use crate::types::TicketId;

/// The paths under `/api/actions/` that are buttons.
pub(crate) const ACTIONS: [&str; 5] = [
    "pause",
    "resume",
    "stop-lane",
    "restart-role",
    "restart-workers",
];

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
    why: String,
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
    /// The reason and the since the stored pause holds.
    Pause(Option<String>, crate::types::Timestamp),
    Resume,
    Stop(TicketId),
    /// `restart` goes to the first hosts' workers, which are connected; the
    /// second are not.
    Restart(Vec<String>, Vec<String>),
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Refusal> {
    serde_json::from_value(value)
        .map_err(|error| Refusal::new(400, format!("the body is not the JSON asked for: {error}")))
}

/// The break-glass pause page and its script (console-api.md, The page's end).
const PAUSE: &str = include_str!("../../../console/pause.html");
pub(super) const PAUSE_JS: &str = include_str!("../../../console/pause.js");

/// The pause page's policy: its own script, reading and writing only its
/// own origin, framed by nothing.
const PAUSE_CSP: &str = "default-src 'none'; script-src 'self'; connect-src 'self'; \
                         style-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'none'; \
                         base-uri 'none'";

/// The pause page with no session: one button that signs in with the
/// passkey; the script reloads the page once it has.
const PAUSE_SIGN_IN: &str = "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
    <title>Yard: sign in to pause</title>\
    <style>body{font:17px system-ui,sans-serif;margin:0 auto;padding:16px;max-width:560px}\
    button{font:inherit;min-height:44px;padding:0 16px}</style>\
    <h1>Sign in to pause or resume Yard.</h1>\
    <p><button id=\"signin\" type=\"button\">Sign in with your passkey</button></p>\
    <p id=\"status\" role=\"status\" aria-live=\"polite\"></p>\
    <script src=\"/pause.js\"></script>";

impl Console {
    /// `GET /pause`: the break-glass pause page (console-api.md, The
    /// page's end). A session gets the page; none gets the passkey sign-in,
    /// as the file viewer does. `GET /pause.js` is its script, either way.
    pub(super) fn pause_page(&self, request: &Request<'_>) -> Answer {
        if request.path == "/pause.js" {
            return Answer::asset("text/javascript; charset=utf-8", PAUSE_JS);
        }
        let signed_in = Store::open_configured(&self.config.get(), self.clock.clone())
            .and_then(|store| self.signed_in(&store, request));
        let mut answer = match signed_in {
            Ok(true) => Answer::asset("text/html; charset=utf-8", PAUSE),
            Ok(false) => Answer::new(401, "text/html; charset=utf-8", PAUSE_SIGN_IN),
            Err(error) => {
                eprintln!("yardd: console /pause: {error}");
                return Answer::error(500, false);
            }
        };
        answer.revalidate = true;
        answer.csp = Some(PAUSE_CSP.to_string());
        answer
    }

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
        // Stop revokes the lane's token and stops its job, and a restart
        // orders the workers, so both wait for a deploy as `yard lane stop`
        // and `yard restart workers` do (worker.md, section 9a).
        if matches!(action, "stop-lane" | "restart-workers") {
            let deploy = Store::open_configured(&self.config.get(), self.clock.clone())
                .and_then(|store| store.unconfirmed_deploy());
            match deploy {
                Ok(None) => {}
                Ok(Some(deploy)) => {
                    let text = super::super::server::deploying_text(&deploy);
                    return Refusal::new(409, text).answer();
                }
                Err(error) => return Refusal::from(error).answer(),
            }
        }
        // Stop parks the ticket under its fence, held alone from before the
        // transaction until it has committed: a start of the ticket's job
        // already past its read of the record has its job started first, and
        // one after reads the park and starts nothing (`Gated::launch`). The
        // scan below, after the commit, then finds every job started before
        // the park. Taken before the state lock, so nothing waits on that
        // lock while a start finishes.
        let fence = match action {
            "stop-lane" => value["ticket"]
                .as_str()
                .and_then(|ticket| ticket.parse::<TicketId>().ok())
                .map(|id| self.shared.starts.stop(id)),
            _ => None,
        };
        // What the worktree held, read before anything is stopped, as for
        // `yard job stop`: a worktree that cannot be read stops nothing. An
        // unknown ticket is the 404 below, not a read error.
        let stop_id = fence.as_ref().and_then(|_| {
            value["ticket"]
                .as_str()
                .and_then(|ticket| ticket.parse::<TicketId>().ok())
        });
        let known = |id: TicketId| {
            Store::open_configured(&self.config.get(), self.clock.clone())
                .ok()
                .is_some_and(|store| store.ticket(id).is_ok())
        };
        let stop_state = match stop_id.filter(|id| known(*id)) {
            Some(id) => match self.lanes.worktree_state(id) {
                Ok(state) => state,
                Err(error) => {
                    drop(fence);
                    let text = format!(
                        "{id}'s worktree could not be read, so nothing was stopped: {error}"
                    );
                    return Refusal::new(409, text).answer();
                }
            },
            None => None,
        };
        // A 409 is the answer, but the challenge is spent all the same. The
        // lock is held from the check to the change.
        let mut refused = None;
        let mut effect = None;
        let mut state = self.shared.lock();
        let done = Store::open_configured(&self.config.get(), self.clock.clone())
            .map(|store| store.with_held_tokens(self.shared.tokens.clone()))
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
                            // A press that changes nothing writes no post.
                            let same = state.paused
                                && state.pause_reason == reason
                                && state.paused_by.as_deref() == Some(OWNER);
                            let post = match same {
                                true => None,
                                false => {
                                    let line = super::super::pause_line(reason.as_deref());
                                    Some(store.action_post(OWNER, None, &line)?.id)
                                }
                            };
                            // Stored in the press's transaction; memory
                            // follows once it commits.
                            let since = state.pause_since(self.clock.now());
                            store.set_pause(&crate::store::Pause {
                                by: OWNER.to_string(),
                                reason: reason.clone(),
                                since,
                            })?;
                            effect = Some(Effect::Pause(reason, since));
                            Ok((json!({ "ok": true, "text": "Launching paused" }), post))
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
                            // A resume of launching that is on changes nothing.
                            let (post, text) = match state.paused {
                                true => (
                                    Some(store.action_post(OWNER, None, "Resumed launching")?.id),
                                    "Launching resumed",
                                ),
                                false => (None, "Launching is already on"),
                            };
                            if state.paused {
                                store.clear_pause()?;
                            }
                            effect = Some(Effect::Resume);
                            Ok((json!({ "ok": true, "text": text }), post))
                        }
                        "stop-lane" => {
                            let StopLane { ticket, why } = parse(value)?;
                            let why = crate::cli::stop_why(&why)
                                .map_err(|_| Refusal::new(400, "say why the lane is stopped"))?
                                .to_string();
                            let unknown = || Refusal::new(404, format!("{ticket} does not exist"));
                            let id: TicketId = ticket.parse().map_err(|_| unknown())?;
                            let found = match store.ticket(id) {
                                Err(StoreError::NoTicket(_)) => return Err(unknown()),
                                found => found?,
                            };
                            if found.state == TicketState::Closed {
                                return refuse(Refusal::new(409, format!("{id} is closed")));
                            }
                            // Any live claim is a lane: this host's passes, a
                            // remote worker's (its jobs run through this
                            // yardd's runner, on the ticket's host) or a
                            // role's. The scan below stops each job on the
                            // host that holds it.
                            if !store.is_claimed(id)? {
                                return refuse(Refusal::new(409, format!("{id} is not running")));
                            }
                            if store.parks()?.iter().any(|park| park.ticket == id) {
                                return refuse(Refusal::new(
                                    409,
                                    format!("{id} is already parked"),
                                ));
                            }
                            let (_, warning) = crate::cli::record_lane_stop(
                                &store,
                                id,
                                OWNER,
                                &why,
                                stop_state.as_ref(),
                            )?;
                            crate::dispatcher::park_stopped(
                                &store,
                                id,
                                OWNER,
                                format!("the owner pressed Stop in Yard: {why}"),
                            )?;
                            let post =
                                store.action_post(OWNER, Some(id), &format!("Stopped {id}"))?;
                            effect = Some(Effect::Stop(id));
                            let mut text = format!("Stopped {id}; it is parked");
                            if let Some(warning) = warning {
                                text = format!("{text}\n{warning}");
                            }
                            Ok((json!({ "ok": true, "text": text }), Some(post.id)))
                        }
                        "restart-role" => {
                            let RestartRole { role } = parse(value)?;
                            if !self.config.get().role_names().contains(&role.as_str()) {
                                return Err(Refusal::new(404, format!("no role is named {role}")));
                            }
                            if store.restart_role_activations(&role)? == 0 {
                                return refuse(Refusal::new(
                                    409,
                                    format!("{role} has nothing running"),
                                ));
                            }
                            let text = format!("Restarting {role}");
                            let post = store.action_post(OWNER, None, &text)?;
                            Ok((json!({"ok": true, "text": text}), Some(post.id)))
                        }
                        "restart-workers" => {
                            let Empty {} = parse(value)?;
                            // Which workers are connected is read here; the
                            // message goes once the transaction commits, so a
                            // failed commit restarts nothing and the one-use
                            // challenge cannot restart them again. The post
                            // is written after the sends, from what they did.
                            let (up, down) = self.workers_up();
                            let text = super::super::restart_text(&up, &down, &[]);
                            if !up.is_empty() {
                                effect = Some(Effect::Restart(up, down));
                            }
                            Ok((json!({ "ok": true, "text": text }), None))
                        }
                        _ => Err(Refusal::new(404, format!("no action is named {action}"))),
                    }
                })
            });
        let (mut stop, mut restart) = (None, None);
        match (&done, effect) {
            (Ok(_), Some(Effect::Pause(reason, since))) => {
                state.pause(OWNER.to_string(), reason, since);
            }
            (Ok(_), Some(Effect::Resume)) => state.resume(),
            (Ok(_), Some(Effect::Stop(id))) => stop = Some(id),
            (Ok(_), Some(Effect::Restart(up, down))) => restart = Some((up, down)),
            _ => {}
        }
        drop(state);
        let mut done = done;
        // The park has committed, or the press failed and parked nothing. The
        // fence stays held across the scan below: a pass that an unpark lets
        // in meanwhile starts its job only after the scan, which would
        // otherwise stop that new job.
        //
        // The park is recorded; now cancel the ticket's job through the job
        // runner. A stop that fails, as a whole or for one job, is retried by
        // the dispatcher's tick: the ticket goes into `unlisted`, or the job
        // into `unstopped`, as when the dispatcher stops it.
        if let Some(id) = stop {
            let stopped = self.lanes.stop_jobs(id, None, &self.shared);
            let pending = {
                let mut state = self.shared.lock();
                crate::dispatcher::note_stop(&mut state, id, &stopped);
                state.unstopped.values().any(|ticket| *ticket == id)
            };
            if let Ok(value) = &mut done
                && (stopped.is_err() || pending)
            {
                let why = match &stopped {
                    Err(error) => format!(" ({error})"),
                    Ok(()) => String::new(),
                };
                value["text"] = json!(format!(
                    "Stopped {id}; it is parked. Its job did not stop yet, and yardd tries again{why}"
                ));
            }
        }
        drop(fence);
        // The restart is committed; now send it. A send that fails, because
        // the worker dropped since the press read who is connected, is told to
        // the owner. The post is written after the sends and names the hosts
        // that took the restart and, apart, those not reached; a press that
        // restarted nothing writes none.
        if let Some((up, down)) = restart {
            let missed = self.restart_workers(&up);
            let reached: Vec<String> = up
                .iter()
                .filter(|host| !missed.contains(host))
                .cloned()
                .collect();
            let text = super::super::restart_text(&reached, &down, &missed);
            let noted = match reached.is_empty() {
                true => Ok(()),
                false => Store::open_configured(&self.config.get(), self.clock.clone())
                    .map(|store| store.with_held_tokens(self.shared.tokens.clone()))
                    .and_then(|store| store.action_post(OWNER, None, &text).map(|_| ())),
            };
            if let Ok(value) = &mut done {
                value["text"] = json!(match &noted {
                    Ok(()) => text,
                    Err(error) => {
                        eprintln!("yardd: console restart-workers: recording the press: {error}");
                        format!("{text}. The press was not recorded as a post")
                    }
                });
            }
        }
        match (refused, done) {
            (Some(refusal), Ok(_)) => refusal.answer(),
            (_, Ok(value)) => Answer::json(200, &value),
            (_, Err(refusal)) => refusal.answer(),
        }
    }

    /// The hosts that run a worker, in config order: those with a worker
    /// connected, and those not connected.
    pub(super) fn workers_up(&self) -> (Vec<String>, Vec<String>) {
        super::super::workers_up(&self.config.get(), &self.shared)
    }

    /// Send `restart` to the worker of each of `hosts`, in order, and return
    /// the hosts it did not reach. The worker re-execs itself; its jobs
    /// outlive it (worker.md, section 5).
    pub(super) fn restart_workers(&self, hosts: &[String]) -> Vec<String> {
        super::super::restart_workers(&self.shared, hosts)
    }
}
