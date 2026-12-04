//! The console over HTTP: the page in `yard/console/` and its API
//! (`docs/design/console-api.md`). Off unless the config has
//! `[console] listen`, which must be a loopback address until the console
//! has sign-in.
//!
//! One thread per connection, at most [`MAX_CONNECTIONS`]; a connection over
//! the cap is closed unanswered. One request per connection, answered with
//! `Connection: close`. `GET` and `HEAD` read. Every other method under
//! `/api/` is a write and runs only past [`Console::admit`], which wants the
//! owner's session and, for a signed write, a passkey assertion over that
//! request ([`passkey`]); `POST` to a topic write then writes, through
//! [`Console::write`].
//!
//! A request must name the console in `Host`: the listen address,
//! `localhost` on its port, or the host of `[console] origin`; anything else
//! gets 421, so a page that rebinds its DNS name to this address reads
//! nothing. Any other method also needs `Origin` to be one of those, over
//! `http` or, for the configured origin, as given; else 403. A client has
//! [`Console::timeout`] to send its whole request, then as long again to
//! read the whole answer, however it spaces its bytes.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Shared, holder};
use crate::config::Config;
use crate::dispatcher::{held_and_running, lanes_in_use};
use crate::ports::clock::Clock;
use crate::store::{Caps, Store};
use crate::types::{TicketId, Timestamp};

/// Connections served at once.
pub const MAX_CONNECTIONS: usize = 16;
/// The request line and headers together.
pub const MAX_HEAD: usize = 8 * 1024;
/// A request body.
pub const MAX_BODY: usize = 64 * 1024;

/// The page's own meta tag allows inline styles and data images, which the
/// app uses; a stricter header would break it, as both policies apply.
/// `frame-ancestors` works only in a header, not in the meta tag.
const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; \
                   frame-ancestors 'none'; form-action 'none'; base-uri 'none'; object-src 'none'";

const INDEX: &str = include_str!("../../console/index.html");
const APP_JS: &str = include_str!("../../console/app.js");
const APP_CSS: &str = include_str!("../../console/app.css");
/// How far back `recorded_answers` on `GET /api/system` reaches, by when
/// each answer was recorded, and how many it lists at most.
const RECORDED_ANSWERS_DAYS: i64 = 30;
const RECORDED_ANSWERS_MAX: i64 = 200;

/// A write route only the tests have: it answers with the passkey's label.
#[cfg(test)]
const TEST_WRITE: &str = "/api/test/write";

const ENROL: &str = include_str!("../../console/enrol.html");
const ENROL_JS: &str = include_str!("../../console/enrol.js");
const ORIGIN_JS: &str = include_str!("../../console/origin.js");
/// The typeface, served from here so the page loads nothing from another origin.
const FONT_REGULAR: &[u8] =
    include_bytes!("../../console/fonts/AtkinsonHyperlegibleNext-Regular.woff2");
const FONT_BOLD: &[u8] = include_bytes!("../../console/fonts/AtkinsonHyperlegibleNext-Bold.woff2");

pub struct Console {
    pub config: Config,
    pub clock: Arc<dyn Clock>,
    pub shared: Arc<Shared>,
    /// How long a client may take to send its whole request, and then to
    /// read the whole answer.
    pub timeout: Duration,
}

/// Bind the console's TCP listener.
pub fn bind(addr: SocketAddr) -> std::io::Result<TcpListener> {
    TcpListener::bind(addr)
}

struct Answer {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    /// The methods a 405 names in `Allow`.
    allow: Option<&'static str>,
    /// A `Set-Cookie` value.
    cookie: Option<String>,
    /// A page or script the browser must revalidate (`Cache-Control: no-cache`).
    revalidate: bool,
}

/// A request read whole, as the routes see it.
struct Request<'a> {
    method: &'a str,
    /// The path: the target without its query.
    path: &'a str,
    /// The request target, query included.
    target: &'a str,
    content_type: Option<&'a str>,
    /// The `X-Yard-Assertion` header: the passkey assertion of a write.
    assertion: Option<&'a str>,
    /// The `X-Yard-Challenge` header: the one-use challenge of a write made
    /// with `[console] signed_writes` off.
    challenge: Option<&'a str>,
    /// The value of the session cookie.
    session: Option<&'a str>,
    body: &'a [u8],
}

impl Answer {
    fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Answer {
        Answer {
            status,
            content_type,
            body: body.into(),
            allow: None,
            cookie: None,
            revalidate: false,
        }
    }

    /// A console page or file: the browser revalidates it, so a rebuilt yardd's script
    /// reaches an open browser.
    fn asset(content_type: &'static str, body: impl Into<Vec<u8>>) -> Answer {
        Answer {
            revalidate: true,
            ..Answer::new(200, content_type, body)
        }
    }

    fn json(status: u16, value: &Value) -> Answer {
        Answer::new(status, "application/json", value.to_string())
    }

    fn error(status: u16, api: bool) -> Answer {
        let reason = reason(status);
        match api {
            true => Answer::json(status, &json!({ "ok": false, "error": reason })),
            false => Answer::new(status, "text/plain; charset=utf-8", format!("{reason}\n")),
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        403 => "Forbidden",
        409 => "Conflict",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        421 => "Misdirected Request",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

/// What reading a request came to. One lives per connection, briefly, so
/// the size of its request variant costs nothing worth a box.
#[allow(clippy::large_enum_variant)]
enum Incoming {
    Request {
        method: String,
        target: String,
        content_type: Option<String>,
        /// The `X-Yard-Assertion` header: the passkey assertion of a write.
        assertion: Option<String>,
        /// The `X-Yard-Challenge` header.
        challenge: Option<String>,
        /// The value of the session cookie.
        session: Option<String>,
        /// The body's bytes that came with the head.
        start: Vec<u8>,
        /// The body's bytes still to read.
        rest: usize,
        host: Option<String>,
        origin: Option<String>,
    },
    /// Answer with this status and close; the flag is whether the request
    /// was a `HEAD`, which gets no body.
    Refuse(u16, bool),
    /// The client sent nothing in time, or went away: close unanswered.
    Drop,
}

impl Console {
    /// Answer connections until the listener fails.
    pub fn serve(self, listener: TcpListener) {
        let listen = match listener.local_addr() {
            Ok(listen) => listen,
            Err(error) => {
                eprintln!("yardd: console listener: {error}");
                return;
            }
        };
        let origin = self.config.console.as_ref().and_then(|c| c.origin.clone());
        let names = Arc::new(Names::new(listen, origin.as_deref()));
        let console = Arc::new(self);
        let open = Arc::new(AtomicUsize::new(0));
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(error) => {
                    eprintln!("yardd: console accept: {error}");
                    continue;
                }
            };
            if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                open.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let (console, ours, names) = (console.clone(), open.clone(), names.clone());
            // No thread for it: the connection drops, the loop goes on.
            let spawned = std::thread::Builder::new().spawn(move || {
                console.connection(&stream, &names);
                ours.fetch_sub(1, Ordering::SeqCst);
            });
            if let Err(error) = spawned {
                open.fetch_sub(1, Ordering::SeqCst);
                eprintln!("yardd: console connection: {error}");
            }
        }
    }

    fn connection(&self, stream: &TcpStream, names: &Names) {
        let mut request = Timed::new(stream, self.timeout);
        let (
            method,
            target,
            content_type,
            (assertion, challenge),
            session,
            mut body,
            rest,
            host,
            origin,
        ) = match read_request(&mut request) {
            Incoming::Request {
                method,
                target,
                content_type,
                assertion,
                challenge,
                session,
                start,
                rest,
                host,
                origin,
            } => (
                method,
                target,
                content_type,
                (assertion, challenge),
                session,
                start,
                rest,
                host,
                origin,
            ),
            Incoming::Refuse(status, head_only) => {
                // The path may not be known, so every refusal is `no-store`.
                let mut answer = Timed::new(stream, self.timeout);
                let _ = write(&mut answer, &Answer::error(status, true), head_only, true);
                return;
            }
            Incoming::Drop => return,
        };
        // Read the whole body, also when no endpoint takes it, so closing
        // does not reset the connection before the client reads the answer.
        let length = body.len() + rest;
        if (&mut request)
            .take(rest as u64)
            .read_to_end(&mut body)
            .is_err()
        {
            return;
        }
        // A body cut short by the client's end of stream is no request.
        if body.len() < length {
            let mut answer = Timed::new(stream, self.timeout);
            let _ = write(
                &mut answer,
                &Answer::error(400, true),
                method == "HEAD",
                true,
            );
            return;
        }
        let path = target.split(['?', '#']).next().unwrap_or("");
        let api = path.starts_with("/api/") || path.starts_with("/auth/");
        let answer = if !host.is_some_and(|host| names.hosts.contains(&host)) {
            Answer::error(421, api)
        } else if method != "GET"
            && method != "HEAD"
            && !origin.is_some_and(|origin| names.origins.contains(&origin))
        {
            Answer::error(403, api)
        } else {
            self.route(&Request {
                method: &method,
                path,
                target: &target,
                content_type: content_type.as_deref(),
                assertion: assertion.as_deref(),
                challenge: challenge.as_deref(),
                session: session.as_deref(),
                body: &body,
            })
        };
        let mut out = Timed::new(stream, self.timeout);
        let _ = write(&mut out, &answer, method == "HEAD", api);
    }

    fn route(&self, request: &Request<'_>) -> Answer {
        let Request {
            method,
            path,
            target,
            content_type,
            body,
            ..
        } = *request;
        let api = path.starts_with("/api/");
        let read = method == "GET" || method == "HEAD";
        // Every write passes here before anything else about it is looked
        // at, but its tier: its target, its route, its content type.
        let by = match api && !read {
            true => match self.admit(request) {
                Ok(by) => Some(by),
                Err(refusal) => return refusal.answer(),
            },
            false => None,
        };
        if !target.starts_with('/') || target.contains("..") {
            return Answer::error(400, api);
        }
        if let Some(route) = path.strip_prefix("/auth/") {
            return self.auth(route, request);
        }
        #[cfg(test)]
        if let Some(by) = &by
            && path == TEST_WRITE
        {
            let reply = json!({ "ok": true, "by": by.label, "signed": by.signed() });
            let done = Store::open(&self.config.database, self.clock.clone())
                .map_err(writes::Refusal::from)
                .and_then(|store| by.run(&store, || Ok((reply, None))));
            return match done {
                Ok(value) => Answer::json(200, &value),
                Err(refusal) => refusal.answer(),
            };
        }
        if let Some(action) = path.strip_prefix("/api/actions/")
            && matches!(action, "pause" | "resume")
        {
            return match (&by, method) {
                (Some(by), "POST") => self.launching(action == "pause", by, content_type, body),
                _ => {
                    let mut answer = Answer::error(405, true);
                    answer.allow = Some("POST");
                    answer
                }
            };
        }
        if let Some(write) = writes::Target::of(path) {
            // `by` is there only for a write past the tiers.
            return match (&by, method) {
                (Some(by), "POST") => self.write(&write, by, content_type, body),
                _ => {
                    let mut answer = Answer::error(405, true);
                    answer.allow = Some("POST");
                    answer
                }
            };
        }
        let _ = by;
        if !read {
            let mut answer = Answer::error(405, api);
            answer.allow = Some("GET, HEAD");
            return answer;
        }
        match path {
            "/" => Answer::asset("text/html; charset=utf-8", INDEX),
            "/app.js" => Answer::asset("text/javascript; charset=utf-8", APP_JS),
            "/app.css" => Answer::asset("text/css; charset=utf-8", APP_CSS),
            "/enrol" => Answer::asset("text/html; charset=utf-8", ENROL),
            "/enrol.js" => Answer::asset("text/javascript; charset=utf-8", ENROL_JS),
            "/origin.js" => Answer::asset("text/javascript; charset=utf-8", ORIGIN_JS),
            "/fonts/AtkinsonHyperlegibleNext-Regular.woff2" => {
                Answer::asset("font/woff2", FONT_REGULAR)
            }
            "/fonts/AtkinsonHyperlegibleNext-Bold.woff2" => Answer::asset("font/woff2", FONT_BOLD),
            "/api/system" => match self.system() {
                Ok(value) => Answer::json(200, &value),
                Err(error) => {
                    eprintln!("yardd: console /api/system: {error}");
                    Answer::error(500, true)
                }
            },
            "/api/status" => self.status(request),
            "/api/activity" => self.read("/api/activity", |store| activity::list(store).map(Some)),
            "/api/tickets" => self.read("/api/tickets", |store| tickets::list(store).map(Some)),
            "/api/roles" => {
                let names = self.config.role_names();
                self.read("/api/roles", |store| roles::list(store, &names).map(Some))
            }
            "/api/needs-you" => {
                self.read("/api/needs-you", |store| topics::needs_you(store).map(Some))
            }
            "/api/topics" => {
                let query = target.split('#').next().unwrap_or("");
                let query = query.split_once('?').map_or("", |(_, query)| query);
                match topics::Query::parse(query) {
                    Some(query) => {
                        self.read("/api/topics", |store| topics::list(store, &query).map(Some))
                    }
                    None => Answer::error(400, true),
                }
            }
            _ => {
                if let Some(id) = path.strip_prefix("/api/tickets/") {
                    match id.parse::<TicketId>() {
                        Ok(id) => self.read("/api/tickets/{id}", |store| tickets::one(store, id)),
                        Err(_) => Answer::error(404, true),
                    }
                } else if let Some(name) = path.strip_prefix("/api/roles/") {
                    let names = self.config.role_names();
                    self.read("/api/roles/{name}", |store| roles::one(store, &names, name))
                } else if let Some(id) = path.strip_prefix("/api/topics/") {
                    match id.parse::<i64>() {
                        Ok(id) => self.read("/api/topics/{id}", |store| topics::one(store, id)),
                        Err(_) => Answer::error(404, true),
                    }
                } else {
                    Answer::error(404, api)
                }
            }
        }
    }

    /// Answer a topic write: every topic write comes through here, and
    /// only past [`Console::admit`].
    fn write(
        &self,
        target: &writes::Target,
        by: &passkey::Admitted,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Answer {
        let json = content_type
            .and_then(|value| value.split(';').next())
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"));
        let done = match json {
            false => Err(writes::Refusal::new(
                415,
                "send the body as Content-Type: application/json",
            )),
            true => Store::open_configured(&self.config, self.clock.clone())
                .map_err(writes::Refusal::from)
                .and_then(|store| {
                    let roles = self.config.role_names();
                    by.run(&store, || writes::run(&store, &roles, target, body))
                }),
        };
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    /// `POST /api/actions/pause` with `{}` or `{"reason"}`, and
    /// `POST /api/actions/resume` with `{}` or `{"confirm": true}`. A resume
    /// answers 409 `confirm`, still consuming its challenge, while the pause
    /// holds a reason or a base branch is red, unless it confirms: checked
    /// against the state at the press, not what the page last loaded.
    fn launching(
        &self,
        pause: bool,
        by: &passkey::Admitted,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Answer {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Pause {
            #[serde(default)]
            reason: Option<String>,
        }
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Resume {
            #[serde(default)]
            confirm: bool,
        }
        let json = content_type
            .and_then(|value| value.split(';').next())
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"));
        if !json {
            return writes::Refusal::new(415, "send the body as Content-Type: application/json")
                .answer();
        }
        let bad = |error: String| {
            writes::Refusal::new(400, format!("the body is not the JSON asked for: {error}"))
                .answer()
        };
        let value = match serde_json::from_slice::<Value>(body) {
            Ok(value) if value.is_object() => value,
            Ok(_) => return bad("it must be an object".into()),
            Err(error) => return bad(error.to_string()),
        };
        // A 409 is the answer, but the challenge is spent all the same. The
        // state changes only once the transaction has committed: a failed
        // commit rolls the challenge back, and the press must not have run.
        // The lock is held from the check to the change.
        enum Effect {
            Pause(Option<String>),
            Resume,
        }
        let mut refused = None;
        let mut effect = None;
        let mut state = self.shared.lock();
        let done = Store::open_configured(&self.config, self.clock.clone())
            .map_err(writes::Refusal::from)
            .and_then(|store| {
                by.run(&store, || {
                    if pause {
                        let Pause { reason } = serde_json::from_value(value)
                            .map_err(|error| writes::Refusal::new(400, error.to_string()))?;
                        let reason = super::pause_reason(reason.as_deref())
                            .map_err(|why| writes::Refusal::new(400, why))?;
                        effect = Some(Effect::Pause(reason));
                        return Ok((json!({ "ok": true, "text": "Launching paused" }), None));
                    }
                    let Resume { confirm } = serde_json::from_value(value)
                        .map_err(|error| writes::Refusal::new(400, error.to_string()))?;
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
                        refused = Some(writes::Refusal::confirm(reasons));
                        return Ok((Value::Null, None));
                    }
                    effect = Some(Effect::Resume);
                    Ok((json!({ "ok": true, "text": "Launching resumed" }), None))
                })
            });
        if done.is_ok() {
            match effect {
                Some(Effect::Pause(reason)) => {
                    state.paused = true;
                    state.pause_reason = reason;
                }
                Some(Effect::Resume) => {
                    state.paused = false;
                    state.pause_reason = None;
                }
                None => {}
            }
        }
        drop(state);
        match (refused, done) {
            (Some(refusal), Ok(_)) => refusal.answer(),
            (_, Ok(value)) => Answer::json(200, &value),
            (_, Err(refusal)) => refusal.answer(),
        }
    }

    /// Answer a read of the store: 200 with the value, 404 for `None`, 500
    /// when the store fails.
    fn read(
        &self,
        what: &str,
        read: impl FnOnce(&Store) -> Result<Option<Value>, crate::store::StoreError>,
    ) -> Answer {
        let value = Store::open_configured(&self.config, self.clock.clone()).and_then(|s| read(&s));
        match value {
            Ok(Some(value)) => Answer::json(200, &value),
            Ok(None) => Answer::error(404, true),
            Err(error) => {
                eprintln!("yardd: console {what}: {error}");
                Answer::error(500, true)
            }
        }
    }

    /// `GET /api/status`: the whole `yard status` payload, to a signed-in
    /// session only.
    fn status(&self, request: &Request<'_>) -> Answer {
        let value = Store::open_configured(&self.config, self.clock.clone()).and_then(|store| {
            let hash = request
                .session
                .map(|value| crate::service::owner::sha256_hex(value.as_bytes()));
            match hash {
                Some(hash) if store.session(&hash)?.is_some() => {
                    super::server::status(&self.config, &self.clock, &self.shared).map(Some)
                }
                _ => Ok(None),
            }
        });
        match value {
            Ok(Some((value, _))) => Answer::json(200, &value),
            Ok(None) => passkey::sign_in("sign in with your passkey").answer(),
            Err(error) => {
                eprintln!("yardd: console /api/status: {error}");
                Answer::error(500, true)
            }
        }
    }

    /// The system table of the console API, from slots, claims and memory.
    pub fn system(&self) -> Result<Value, crate::store::StoreError> {
        let store = Store::open_configured(&self.config, self.clock.clone())?;
        let state = self.shared.lock().clone();
        let service_host = &self.config.service.host;
        let mut hosts = Vec::new();
        for (name, host) in &self.config.hosts {
            let caps = store.caps(name)?.unwrap_or(Caps {
                lanes: host.lanes,
                builds: host.builds,
            });
            let builds_busy = match name == service_host {
                true => self.shared.slots.in_use(),
                false => 0,
            };
            // Only the service host runs passes here; another host's lanes
            // are its claims as the cap counts them.
            let (held, running) = match name == service_host {
                true => held_and_running(&store, &self.shared, name)?,
                false => (store.held_by(&holder(name))?, Default::default()),
            };
            let lanes = lanes_in_use(&store, &held, &running, None)?;
            hosts.push(json!({
                "name": name,
                "lanes": caps.lanes,
                "lanes_busy": lanes.taking.len(),
                "lanes_held_parked": lanes.held_parked.len(),
                "builds": caps.builds,
                "builds_busy": builds_busy,
            }));
        }
        let mains: Vec<Value> = self
            .config
            .repos
            .keys()
            .map(|repo| {
                let state = match state.red.contains(repo) {
                    true => "red",
                    false => "green",
                };
                let name = repo.rsplit('/').next().unwrap_or(repo);
                json!({ "repo": name, "state": state, "note": null })
            })
            .collect();
        // Newest first by creation time; the id breaks a tie, so a clock that stepped back does not reorder them.
        let mut credentials = store.owner_credentials()?;
        credentials.sort_by_key(|c| std::cmp::Reverse((c.created_at.0, c.id)));
        let passkeys: Vec<Value> = credentials
            .iter()
            .map(|credential| {
                json!({
                    "label": credential.label,
                    "kind": passkey::kind(&credential.passkey),
                    "created_at": credential.created_at.0,
                    "last_used_at": credential.last_used_at.map(|at| at.0),
                })
            })
            .collect();
        let since = Timestamp(self.clock.now().0 - RECORDED_ANSWERS_DAYS * 86_400_000);
        let recorded_answers: Vec<Value> = store
            .recorded_answers(since, RECORDED_ANSWERS_MAX)?
            .into_iter()
            .map(|(decision, recorded_at)| {
                json!({
                    "decision": decision.name(),
                    "text": decision.text,
                    "role": decision.recorded_by,
                    "said_at": decision.said_at.map(|at| at.0),
                    "recorded_at": recorded_at.0,
                    "topic": decision.topic,
                    "retracted": decision.retracted_at.is_some(),
                })
            })
            .collect();
        Ok(json!({
            "hosts": hosts,
            "launching": {
                "on": !state.paused,
                "paused_by": if state.paused { Some("owner") } else { None },
                "reason": state.pause_reason,
            },
            "mains": mains,
            "quota": [],
            "backup": {
                "last_at": newest_backup(&self.config.service.backup_dir).map(|at| at.0),
                "target": "a directory on the yardd host",
                "nightly_at": null,
                "nightly_ok": null,
            },
            "passkeys": passkeys,
            "recorded_answers": recorded_answers,
        }))
    }
}

/// The time of the newest `yard-<ms>.db` in `dir`.
fn newest_backup(dir: &Path) -> Option<Timestamp> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| {
            let name = entry.ok()?.file_name();
            let name = name.to_str()?;
            name.strip_prefix("yard-")?
                .strip_suffix(".db")?
                .parse()
                .ok()
        })
        .max()
        .map(Timestamp)
}

/// The names a request may give the console: `host[:port]` for `Host`, and
/// `scheme://host[:port]` for `Origin`, all lower case.
struct Names {
    hosts: Vec<String>,
    origins: Vec<String>,
}

impl Names {
    fn new(listen: SocketAddr, origin: Option<&str>) -> Names {
        let mut hosts = vec![listen.to_string(), format!("localhost:{}", listen.port())];
        let mut origins: Vec<String> = hosts.iter().map(|host| format!("http://{host}")).collect();
        if let Some((origin, host)) = origin.and_then(crate::config::canonical_origin) {
            hosts.push(host);
            origins.push(origin);
        }
        Names { hosts, origins }
    }
}

/// A connection's stream that fails with `TimedOut` once its deadline
/// passes, so a client that spaces its bytes cannot outlast it.
struct Timed<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl<'a> Timed<'a> {
    fn new(stream: &'a TcpStream, timeout: Duration) -> Timed<'a> {
        Timed {
            stream,
            until: Instant::now() + timeout,
        }
    }

    fn left(&self) -> std::io::Result<Option<Duration>> {
        let left = self.until.saturating_duration_since(Instant::now());
        match left.is_zero() {
            true => Err(std::io::ErrorKind::TimedOut.into()),
            false => Ok(Some(left)),
        }
    }
}

impl Read for Timed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stream.set_read_timeout(self.left()?)?;
        let mut stream = self.stream;
        stream.read(buf)
    }
}

impl Write for Timed<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.set_write_timeout(self.left()?)?;
        let mut stream = self.stream;
        stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut stream = self.stream;
        stream.flush()
    }
}

/// Read the request line and headers, and the body's length.
fn read_request(stream: &mut impl Read) -> Incoming {
    let mut head = Vec::new();
    let mut byte = [0u8; 1024];
    let end = loop {
        if let Some(at) = find(&head, b"\r\n\r\n") {
            break at;
        }
        if head.len() > MAX_HEAD {
            return refuse(431, &head);
        }
        match stream.read(&mut byte) {
            Ok(0) | Err(_) => return Incoming::Drop,
            Ok(read) => head.extend_from_slice(&byte[..read]),
        }
    };
    if end + 4 > MAX_HEAD {
        return refuse(431, &head);
    }
    // Bytes after the head are the start of the body; they are read away
    // with the rest of it.
    let already = head.len() - (end + 4);
    let Ok(text) = std::str::from_utf8(&head[..end]) else {
        return refuse(400, &head);
    };
    let mut lines = text.split("\r\n");
    let mut parts = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return refuse(400, &head);
    };
    if !version.starts_with("HTTP/1.") {
        return refuse(400, &head);
    }
    let mut body = 0usize;
    let mut content_type = None;
    let mut assertion = None;
    let mut challenge = None;
    let mut session = None;
    let (mut host, mut origin) = (None, None);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return refuse(400, &head);
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            match value.parse::<usize>() {
                Ok(length) => body = length,
                Err(_) => return refuse(400, &head),
            }
        } else if name.eq_ignore_ascii_case("content-type") {
            content_type = Some(value.to_string());
        } else if name.eq_ignore_ascii_case(passkey::ASSERTION_HEADER) {
            assertion = Some(value.to_string());
        } else if name.eq_ignore_ascii_case(passkey::CHALLENGE_HEADER) {
            challenge = Some(value.to_string());
        } else if name.eq_ignore_ascii_case("cookie") {
            let named = value.split(';').find_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                (key.trim() == passkey::SESSION_COOKIE).then(|| value.trim().to_string())
            });
            session = session.or(named);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            // The app sends a length, so no chunked reader.
            return refuse(400, &head);
        } else if name.eq_ignore_ascii_case("host") || name.eq_ignore_ascii_case("origin") {
            let slot = match name.eq_ignore_ascii_case("host") {
                true => &mut host,
                false => &mut origin,
            };
            // Two of either leave which one counts to the reader: refuse.
            if slot.replace(value.to_ascii_lowercase()).is_some() {
                return refuse(400, &head);
            }
        }
    }
    if body > MAX_BODY {
        return refuse(413, &head);
    }
    let mut start = head[end + 4..].to_vec();
    start.truncate(body);
    Incoming::Request {
        method: method.to_string(),
        target: target.to_string(),
        content_type,
        assertion,
        challenge,
        session,
        start,
        rest: body.saturating_sub(already),
        host,
        origin,
    }
}

fn refuse(status: u16, head: &[u8]) -> Incoming {
    Incoming::Refuse(status, head.starts_with(b"HEAD "))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn write(
    stream: &mut impl Write,
    answer: &Answer,
    head_only: bool,
    api: bool,
) -> std::io::Result<()> {
    let mut out = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\
         Content-Security-Policy: {CSP}\r\nX-Content-Type-Options: nosniff\r\n\
         X-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n",
        answer.status,
        reason(answer.status),
        answer.content_type,
        answer.body.len(),
    );
    if api {
        out += "Cache-Control: no-store\r\n";
    } else if answer.revalidate {
        out += "Cache-Control: no-cache\r\n";
    }
    if let Some(allow) = answer.allow {
        out += &format!("Allow: {allow}\r\n");
    }
    if let Some(cookie) = &answer.cookie {
        out += &format!("Set-Cookie: {cookie}\r\n");
    }
    out += "\r\n";
    stream.write_all(out.as_bytes())?;
    if !head_only {
        stream.write_all(&answer.body)?;
    }
    stream.flush()
}

mod activity;
mod passkey;
mod roles;
#[cfg(test)]
use passkey::CHALLENGE_LIFE;
pub use passkey::relying_party;
mod tickets;
mod topics;
mod writes;

#[cfg(test)]
mod tests;
