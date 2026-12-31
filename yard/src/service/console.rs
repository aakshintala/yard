//! The console over HTTP: its API, and the break-glass pages in
//! `yard/console/` (`docs/design/console-api.md`). Off unless the config has
//! `[console] listen`, which must be a loopback address until the console
//! has sign-in. The system table lives in `system`; edit this module for
//! the server and routes; HTTP plumbing lives in `http`.
//!
//! One thread per connection, at most [`MAX_CONNECTIONS`]; a connection over
//! the cap is closed unanswered. Once its request is read, a command counts
//! against [`MAX_COMMANDS`] and any other request against [`MAX_REQUESTS`],
//! so neither takes the other's room; a heavy read counts against a cap of
//! its own instead ([`heavy`]). One over any of these is answered 503. One
//! request per connection, answered with `Connection: close`.
//!
//! `GET` and `HEAD` read; under `/api/` a read runs
//! only past [`Console::reader`]: the owner's session or a role's token, a
//! job's token on the session log's reads alone (401 `sign_in` with no
//! credential, 403 `forbidden` past its scope). Every other method under
//! `/api/` is a write and runs only past [`Console::admit`], which wants the
//! owner's session and, for a signed write, a passkey assertion over that
//! request ([`passkey`]); `POST` to a topic write then writes, through
//! [`Console::write`].
//!
//! A request must name the console in `Host`: the listen address,
//! `localhost` on its port, or the host of `[console] origin`; anything else
//! gets 421, so a page that rebinds its DNS name to this address reads
//! nothing. Any other method also needs `Origin` to be one of those, over
//! `http` or, for the configured origin, as given; else 403, unless the
//! request carries its session as `Authorization: Bearer`. A client has
//! [`Console::timeout`] to send its whole request, then as long again to
//! read the whole answer, however it spaces its bytes.

use std::io::Read;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::drops::tcp_peer;
use super::{Lanes, Shared};
use crate::dispatcher::host_lanes;
use crate::ports::clock::Clock;
use crate::store::Store;
use crate::types::{TicketId, Timestamp};
use http::{
    Answer, Incoming, Names, Request, Timed, bearer, peer_closed, query_of, read_request,
    refused_head, write,
};
#[cfg(test)]
pub(crate) use http::{MAX_BODY, MAX_HEAD};
use places::{MAX_COMMANDS, MAX_CONNECTIONS, MAX_REQUESTS, MAX_WAITS, MAX_WEB};

/// The enrol page's own meta tag allows inline styles and data images, and
/// the pages use inline styles; a stricter header would break them, as both
/// policies apply.
/// `frame-ancestors` works only in a header, not in the meta tag.
const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; \
                   frame-ancestors 'none'; form-action 'none'; base-uri 'none'; object-src 'none'";

/// `/`: one line saying the page moved to the Yard app, and links to the
/// break-glass pages (console-api.md, The page's end). No script.
const HOME: &str = include_str!("../../console/home.html");

/// The network API: one `Request` per `POST`, with a bearer token
/// (identities.md, section 2).
pub(crate) const COMMAND: &str = "/v1/command";

/// The file a device reads to let the Yard app use the console's passkey.
const APP_SITE_ASSOCIATION: &str = "/.well-known/apple-app-site-association";

/// The owner's picture: `POST` sets it from the body's bytes, `DELETE`
/// clears it (console-api.md, Amendment 2026-12-05 (6)).
const PICTURE: &str = "/api/picture";
/// The most of a picture write's body that is taken: twice the limit. A
/// body over it is refused with the picture's size refusal (400 `size`)
/// from its declared length, unread, not as a request too large.
const PICTURE_READ_MAX: usize = 2 * crate::store::PICTURE_MAX_BYTES;
/// A name's picture, read by a signed-in session.
const PICTURES: &str = "/api/pictures/";
/// `POST /api/files`: an upload, its bytes the body, taken to
/// `[console] file_max_bytes`.
const FILES: &str = "/api/files";
/// `GET` and `DELETE /api/files/{id}`.
const FILES_ONE: &str = "/api/files/";
/// `POST /api/files/blocked`: a browser's report of a load a file's policy
/// blocked. No session, outside the `Origin` rule, at most
/// [`BLOCKED_MAX`] bytes.
const FILES_BLOCKED: &str = "/api/files/blocked";
const BLOCKED_MAX: usize = 4 * 1024;
/// `GET /files/{id}`: the viewer.
const VIEWER: &str = "/files/";
/// The viewer page's policy: it frames only its own origin.
const VIEWER_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; frame-src 'self'";
/// The viewer's sign-in page: its own script, which signs in with the passkey
/// and reloads. It frames nothing.
const VIEWER_SIGN_IN_CSP: &str =
    "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'unsafe-inline'";
/// An image's and a PDF's policy: nothing loads, and it runs sealed.
const SEALED_CSP: &str = "default-src 'none'; sandbox";

/// A write route only the tests have: it answers with the passkey's label.
#[cfg(test)]
const TEST_WRITE: &str = "/api/test/write";

const ENROL: &str = include_str!("../../console/enrol.html");
const ENROL_JS: &str = include_str!("../../console/enrol.js");
const VIEWER_JS: &str = include_str!("../../console/viewer.js");
const ORIGIN_JS: &str = include_str!("../../console/origin.js");

pub struct Console {
    pub config: crate::config::Live,
    pub clock: Arc<dyn Clock>,
    pub shared: Arc<Shared>,
    /// What stop-lane cancels a ticket's jobs through.
    pub lanes: Arc<dyn Lanes>,
    /// How long a client may take to send its whole request, and then to
    /// read the whole answer.
    pub timeout: Duration,
}

/// Bind the console's TCP listener.
pub fn bind(addr: SocketAddr) -> std::io::Result<TcpListener> {
    TcpListener::bind(addr)
}

fn request_kind(method: &str, path: &str) -> Option<String> {
    if method == "GET" || method == "HEAD" {
        return get::Route::of(path).map(|route| format!("{method} {}", route.name()));
    }
    if !matches!(method, "POST" | "PUT" | "PATCH" | "DELETE") {
        return None;
    }
    if let Some(route) = path.strip_prefix("/auth/")
        && passkey::AUTH_ROUTES.contains(&route)
    {
        return Some(format!("{method} /auth/{route}"));
    }
    if path == FILES_BLOCKED {
        return Some(format!("{method} files blocked"));
    }
    if let Some(target) = writes::Target::of(path) {
        let name = format!("{target:?}");
        let name = name.split(['(', ' ']).next()?;
        return Some(format!("{method} {name}"));
    }
    if let Some(action) = path.strip_prefix("/api/actions/")
        && actions::ACTIONS.contains(&action)
    {
        return Some(format!("{method} action {action}"));
    }
    if push::routed(path) {
        return Some(format!("{method} push"));
    }
    None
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
        let console = Arc::new(self);
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(error) => {
                    eprintln!("yardd: console accept: {error}");
                    continue;
                }
            };
            let peer = tcp_peer(&stream);
            let Some(place) = console.shared.places.connections.place() else {
                let reason = format!("{MAX_CONNECTIONS} connections are open");
                console.shared.drops.note(&peer, &reason);
                continue;
            };
            let us = console.clone();
            // No thread for it: the connection drops, the loop goes on.
            let spawned = std::thread::Builder::new()
                .name("console-request".to_string())
                .spawn(move || {
                    let mut measured = us.shared.requests.guard(&*us.clock);
                    // The origin in force when the request arrives, so a reload
                    // of `console.origin` takes effect with no restart.
                    let config = us.config.get();
                    let origin = config.console.as_ref().and_then(|c| c.origin.clone());
                    let rp_id = config.console.as_ref().and_then(|c| c.rp_id.clone());
                    let names = Names::new(listen, origin.as_deref(), rp_id.as_deref());
                    us.connection(&stream, &names, &mut measured);
                    // Before the stream closes, so a client that saw its answer
                    // end finds the place free.
                    drop(place);
                });
            // The closure that was not run gave its place back as it dropped.
            if let Err(error) = spawned {
                let reason = format!("no thread for its connection: {error}");
                console.shared.drops.note(&peer, &reason);
            }
        }
    }

    fn connection(
        &self,
        stream: &TcpStream,
        names: &Names,
        measured: &mut super::requests::Guard<'_>,
    ) {
        let peer = tcp_peer(stream);
        let dropped = |reason: &str| self.shared.drops.note(&peer, reason);
        timing::start();
        let mut request = Timed::new(stream, self.timeout);
        let (
            method,
            target,
            content_type,
            (assertion, challenge),
            (session, authorization),
            mut body,
            rest,
            host,
            origin,
            (fetch_dest, fetch_site, file_name, visible),
            (encoding, condition),
        ) = match read_request(&mut request, || self.file_max_bytes()) {
            Incoming::Request {
                method,
                target,
                content_type,
                assertion,
                challenge,
                session,
                authorization,
                fetch,
                start,
                rest,
                host,
                origin,
                web_headers,
            } => (
                method,
                target,
                content_type,
                (assertion, challenge),
                (session, authorization),
                start,
                rest,
                host,
                origin,
                fetch,
                web_headers,
            ),
            Incoming::Refuse(status, head_only) => {
                dropped(&format!("{status}: {}", refused_head(status)));
                // The path may not be known, so every refusal is `no-store`.
                let mut answer = Timed::new(stream, self.timeout);
                let _ = write(&mut answer, &Answer::error(status, true), head_only, true);
                return;
            }
            Incoming::TooLarge {
                status,
                reason,
                rest,
                head_only,
            } => {
                dropped(&format!("{status}: {reason}"));
                let answer = writes::Refusal::coded(status, "size", &reason).answer();
                let mut out = Timed::new(stream, self.timeout);
                let _ = write(&mut out, &answer, head_only, true);
                // The body is neither kept nor measured, but its bytes are
                // read away until the deadline: closing on unread bytes
                // resets the connection and the client never sees the answer.
                let _ = std::io::copy(&mut (&mut request).take(rest as u64), &mut std::io::sink());
                return;
            }
            Incoming::Drop => {
                return dropped("closed or fell silent before its request head was whole");
            }
        };
        let path = target.split(['?', '#']).next().unwrap_or("");
        if path == COMMAND {
            measured.kind("command refused".into());
        }
        // Read the whole body, also when no endpoint takes it, so closing
        // does not reset the connection before the client reads the answer.
        let length = body.len() + rest;
        if let Err(error) = (&mut request).take(rest as u64).read_to_end(&mut body) {
            return dropped(&format!("its body was not read: {error}"));
        }
        // A body cut short by the client's end of stream is no request.
        if body.len() < length {
            dropped("400: its body ended before its Content-Length");
            let mut answer = Timed::new(stream, self.timeout);
            let _ = write(
                &mut answer,
                &Answer::error(400, true),
                method == "HEAD",
                true,
            );
            return;
        }
        timing::mark("request");
        let api_read = path.starts_with("/api/") && (method == "GET" || method == "HEAD");
        let heavy = api_read && heavy::is(path);
        // Held until the answer is written. The reasons name the cap before
        // their first `: `, so each cap has its own line in the log.
        let places = &self.shared.places;
        let mut place = None;
        let over = if path == COMMAND {
            place = places.commands.place();
            place.is_none().then(|| {
                dropped(&format!("{MAX_COMMANDS} commands are open: answered 503"));
                // No body: the client asks again on a 503 with no yard
                // answer, and takes one that carries an error as final.
                Answer {
                    retry: true,
                    ..Answer::new(503, "text/plain; charset=utf-8", "")
                }
            })
        } else if path == "/app" || path.starts_with("/app/") {
            place = places.web.place();
            place.is_none().then(|| {
                dropped(&format!(
                    "{MAX_WEB} web app requests are open: answered 503"
                ));
                Answer::busy("too many web app requests at once, retry")
            })
        } else if !heavy {
            place = places.requests.place();
            place.is_none().then(|| {
                dropped(&format!("{MAX_REQUESTS} requests are open: answered 503"));
                Answer::busy("too many requests at once, retry")
            })
        } else {
            // A heavy read takes its own place once its reader is known.
            None
        };
        if let Some(answer) = over {
            let mut out = Timed::new(stream, self.timeout);
            if let Err(error) = write(&mut out, &answer, method == "HEAD", true) {
                dropped(&format!("its answer could not be written: {error}"));
            }
            return;
        }
        // The network API takes a bearer token, never the session: the
        // console's Host, Origin and session checks guard cookies, so they
        // do not apply to it.
        if path == COMMAND {
            let from = stream
                .peer_addr()
                .map_or_else(|_| "unknown".to_string(), |addr| addr.to_string());
            let answer = self.command(
                &method,
                (content_type.as_deref(), authorization.as_deref()),
                &body,
                &from,
                &mut || peer_closed(stream),
                measured,
            );
            // A write to a client that already left still succeeds here, so
            // that is asked first.
            let left = answer.read_job.is_some() && peer_closed(stream);
            let mut out = Timed::new(stream, self.timeout);
            match write(&mut out, &answer, method == "HEAD", true) {
                Ok(()) if left => {}
                Ok(()) => self.server().delivered(answer.read_job),
                // Logged through the limiter `drops::tests` tests, as an OS failure cannot be made on demand.
                Err(error) => dropped(&format!("its answer could not be written: {error}")),
            }
            return;
        }
        let api = path.starts_with("/api/") || path.starts_with("/auth/");
        if path == "/app" || path.starts_with("/app/") {
            let mut out = Timed::new(stream, Duration::from_secs(60));
            if !host.as_ref().is_some_and(|host| names.hosts.contains(host)) {
                dropped("421: its Host names no address of the console");
                let _ = write(
                    &mut out,
                    &Answer::error(421, false),
                    method == "HEAD",
                    false,
                );
            } else {
                let config = self.config.get();
                let root = config
                    .console
                    .as_ref()
                    .map(|c| c.web_dir.as_path())
                    .unwrap_or(Path::new("/usr/local/share/yard/web"));
                if let Err(error) = web::serve(
                    &mut out,
                    root,
                    &method,
                    path,
                    encoding.as_deref().unwrap_or(""),
                    condition.as_deref().unwrap_or(""),
                ) {
                    dropped(&format!("its answer could not be written: {error}"));
                }
            }
            return;
        }
        // A request with a bearer token is that token's alone: the cookie
        // is not read, and a token that is no live session is 401 whatever
        // cookie came with it. A live one is not held to the `Origin` rule,
        // which guards a browser's cookie: a page on another site cannot
        // add this header without a preflight, which yardd never grants.
        let bearer = bearer(authorization.as_deref());
        // The app association file is public and read-only, and a device
        // fetches it from the `rp_id` host on port 443, where the owner may
        // forward it from (app.md, Server): that host is also taken for it.
        let association = path == APP_SITE_ASSOCIATION
            && (method == "GET" || method == "HEAD")
            && host
                .as_ref()
                .is_some_and(|host| names.association.contains(host));
        let answer = if !association && !host.is_some_and(|host| names.hosts.contains(&host)) {
            dropped("421: its Host names no address of the console");
            Answer::error(421, api)
        } else if path.starts_with("/api/") && method != "GET" && method != "HEAD" && !routed(path)
        {
            // A write to a path with no route is 404 before any session,
            // bearer or challenge check: refused as wanting a sign-in or a
            // challenge, it reads as a broken sign-in.
            writes::Refusal::new(404, "not_found").answer()
        } else if let Some(Err(refusal)) = bearer
            // The session log's routes take a job's token too, and resolve
            // the bearer themselves (harness.md section 3); every other read
            // under `/api/` is judged just below.
            .filter(|_| sessions::Route::of(path).is_none() && !api_read)
            .map(|token| {
                let live = self.live(token);
                timing::mark("session");
                live
            })
        {
            dropped(&format!("{}: {}", refusal.status, refusal.error));
            refusal.answer()
        } else if let Some(Err(refusal)) = (api_read && sessions::Route::of(path).is_none())
            // Every read under `/api/` wants a reader, before its route is
            // looked at, so no read route is open (t-1187).
            .then(|| self.reader(bearer, session.as_deref()))
        {
            dropped(&format!("{}: {}", refusal.status, refusal.error));
            refusal.answer()
        } else if bearer.is_none()
            && method != "GET"
            && method != "HEAD"
            // A browser's report from a sealed file carries no console
            // `Origin`: it is taken without one, and changes nothing but
            // the record of what was blocked.
            && path != FILES_BLOCKED
            && !origin.is_some_and(|origin| names.origins.contains(&origin))
        {
            dropped("403: its Origin is not the console's");
            Answer::error(403, api)
        } else if heavy && !self.hold_heavy(&mut place) {
            let open = heavy::MAX_OPEN;
            dropped(&format!("{open} large reads are open: answered 503"));
            Answer::busy("too many large reads at once, retry")
        } else {
            if let Some(kind) = request_kind(&method, path) {
                measured.kind(kind);
            }
            self.route(&Request {
                method: &method,
                path,
                target: &target,
                content_type: content_type.as_deref(),
                assertion: assertion.as_deref(),
                challenge: challenge.as_deref(),
                session: bearer.or(session.as_deref()),
                bearer: bearer.is_some(),
                fetch: (fetch_dest.as_deref(), fetch_site.as_deref()),
                file_name: file_name.as_deref(),
                visible: visible.as_deref(),
                body: &body,
            })
        };
        let mut out = Timed::new(stream, self.timeout);
        if let Err(error) = write(&mut out, &answer, method == "HEAD", api) {
            // As above: logged through the limiter `drops::tests` tests.
            dropped(&format!("its answer could not be written: {error}"));
        }
        timing::mark("write");
        if path.starts_with("/api/")
            && let Some(line) = timing::finish(&format!("{method} {path}"), timing::SLOW)
        {
            eprintln!("yardd: {line}");
        }
    }

    /// Take a heavy read's place, held until its answer is written; `false`
    /// when they are all taken.
    fn hold_heavy(&self, place: &mut Option<places::Place>) -> bool {
        *place = self.shared.heavy.place();
        place.is_some()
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
        // Before admission, uploads, sign-in challenges or any other route
        // can write: an undo must have nothing to discard.
        if !read && path != COMMAND {
            let deploy = Store::open_read_only(&self.config.get().database, self.clock.clone())
                .and_then(|store| store.unconfirmed_deploy());
            match deploy {
                Ok(None) => {}
                Ok(Some(deploy)) => {
                    return writes::Refusal::new(409, super::server::deploying_text(&deploy))
                        .answer();
                }
                Err(error) => return writes::Refusal::from(error).answer(),
            }
        }
        if api && read {
            self.in_view(request);
            timing::mark("in view");
        }
        // A report needs no session: the sealed page that sends it has none.
        if path == FILES_BLOCKED {
            return self.file_blocked(method, body);
        }
        // Every write passes here before anything else about it is
        // looked at, but its tier: its target, its route, its content type.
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
        if read {
            return self.get(request);
        }
        if let Some(route) = path.strip_prefix("/auth/") {
            return self.auth(route, request);
        }
        #[cfg(test)]
        if let Some(by) = &by
            && path == TEST_WRITE
        {
            let reply = json!({ "ok": true, "by": by.label, "signed": by.signed() });
            let done = Store::open(&self.config.get().database, self.clock.clone())
                .map_err(writes::Refusal::from)
                .and_then(|store| by.run(&store, || Ok((reply, None))));
            return match done {
                Ok(value) => Answer::json(200, &value),
                Err(refusal) => refusal.answer(),
            };
        }
        if let Some(action) = path.strip_prefix("/api/actions/")
            && actions::ACTIONS.contains(&action)
        {
            return match (&by, method) {
                (Some(by), "POST") => self.action(action, by, content_type, body),
                _ => {
                    let mut answer = Answer::error(405, true);
                    answer.allow = Some("POST");
                    answer
                }
            };
        }
        if path == PICTURE {
            return match (&by, method) {
                (Some(by), "POST" | "DELETE") => self.picture_write(by, method, content_type, body),
                _ => {
                    let mut answer = Answer::error(405, true);
                    answer.allow = Some("POST, DELETE");
                    answer
                }
            };
        }
        if path == FILES || path.starts_with(FILES_ONE) {
            return self.files(request, by.as_ref());
        }
        if push::routed(path) {
            return self.push(request, by.as_ref());
        }
        if let (Some(by), "POST") = (&by, method) {
            match writes::Target::of(path) {
                Some(writes::Target::Settings) => {
                    return self.settings_write(by, content_type, body);
                }
                Some(writes::Target::Passkey(id)) => {
                    return self.passkey_write(by, &id, content_type, body);
                }
                _ => {}
            }
        }
        // `GET /api/topics` reads; `POST` to the same path starts a thread, and
        // `GET /api/settings` reads what `POST` to it sets.
        if let Some(write) = writes::Target::of(path)
            && !(read
                && matches!(
                    write,
                    writes::Target::Open
                        | writes::Target::Settings
                        | writes::Target::Shelve(_)
                        | writes::Target::ShelveDirect(_)
                ))
        {
            // `by` is there only for a write past the tiers. A reaction is
            // taken back by a `DELETE` of the path that adds it.
            return match (&by, method, write) {
                (Some(by), "POST", writes::Target::SeenIn(_)) => {
                    let name = query_of(target)
                        .split('&')
                        .find_map(|pair| pair.strip_prefix("in=").and_then(files::percent_decode));
                    match name {
                        Some(name) if !name.is_empty() => {
                            let write = writes::Target::SeenIn(name);
                            self.write(&write, by, content_type, body)
                        }
                        _ => writes::Refusal::new(400, "name the channel: in=<channel>").answer(),
                    }
                }
                (Some(by), "POST", write) if !matches!(write, writes::Target::ShelfItem(_)) => {
                    self.write(&write, by, content_type, body)
                }
                (Some(by), "DELETE", writes::Target::React(id)) => {
                    self.write(&writes::Target::Unreact(id), by, content_type, body)
                }
                (Some(by), "DELETE", writes::Target::ShelfItem(id)) => {
                    self.write(&writes::Target::Unshelve(id), by, content_type, body)
                }
                (_, _, write) => {
                    let mut answer = Answer::error(405, true);
                    answer.allow = Some(match write {
                        writes::Target::React(_) => "POST, DELETE",
                        writes::Target::ShelfItem(_) => "DELETE",
                        _ => "POST",
                    });
                    answer
                }
            };
        }
        let _ = by;
        let mut answer = Answer::error(405, api);
        answer.allow = Some("GET, HEAD");
        answer
    }

    /// The largest upload, as the config in force sets it.
    fn file_max_bytes(&self) -> u64 {
        let file = self.config.get();
        match Store::open_configured(&file, self.clock.clone()) {
            Ok(store) => crate::settings::file_limits(&file, &store).max_bytes,
            Err(error) => {
                eprintln!("yardd: console: opening the store for an upload's limit: {error}");
                file.file_limits().max_bytes
            }
        }
    }

    /// `GET /.well-known/apple-app-site-association`: the app identifiers
    /// of `[console] app_ids` under `webcredentials`; 404 while it is unset.
    fn app_site_association(&self) -> Answer {
        match self.config.get().console.as_ref().map(|c| &c.app_ids) {
            Some(apps) if !apps.is_empty() => {
                Answer::json(200, &json!({ "webcredentials": { "apps": apps } }))
            }
            _ => Answer::error(404, false),
        }
    }

    /// Answer `POST /v1/command`: the socket's `Request`, without `token`,
    /// as JSON, and `Authorization: Bearer <token>`. The answer is the
    /// socket's `Response`: 200 once the token is accepted, whatever the
    /// command came to, and 401 when it is not. A request with a session
    /// cookie and no bearer is refused like any other with no bearer.
    fn command(
        &self,
        method: &str,
        headers: (Option<&str>, Option<&str>),
        body: &[u8],
        from: &str,
        gone: &mut dyn FnMut() -> bool,
        measured: &mut super::requests::Guard<'_>,
    ) -> Answer {
        let (content_type, authorization) = headers;
        use super::server::{Request as Command, Response};
        // Every answer is a `Response`, so the client reads one shape.
        let error = |status: u16, message: &str| {
            let response = Response::Error(message.into());
            Answer::new(
                status,
                "application/json",
                serde_json::to_vec(&response).unwrap_or_default(),
            )
        };
        if method != "POST" {
            let mut answer = error(405, "send the command with POST");
            answer.allow = Some("POST");
            return answer;
        }
        let bearer = bearer(authorization).filter(|token| !token.is_empty());
        let Some(bearer) = bearer else {
            self.shared.drops.note(
                super::server::from_ip(from),
                "refused: 401: no Authorization: Bearer token",
            );
            return error(401, "unauthorized");
        };
        let json = content_type
            .and_then(|value| value.split(';').next())
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"));
        if !json {
            return error(415, "send the body as Content-Type: application/json");
        }
        let request: Command = match serde_json::from_slice(body) {
            Ok(request) => request,
            Err(problem) => return error(400, &format!("bad request: {problem}")),
        };
        if request.token.is_some() {
            return error(
                400,
                "send the token as Authorization: Bearer, not in the body",
            );
        }
        // A wait holds its connection and a thread for as long as it lasts, so
        // only so many at once: the other places stay for shorter commands.
        let waiting = matches!(request.command, crate::cli::Command::Wait(_));
        let place = waiting.then(|| self.shared.places.waits.place());
        if let Some(None) = place {
            self.shared.drops.note(
                super::server::from_ip(from),
                &format!("{MAX_WAITS} waits are open: answered 503"),
            );
            return error(503, "busy: too many waits at once, retry");
        }
        let (accepted, response, read_job) =
            self.server()
                .answer_bearer_measured(&request, bearer, from, gone, &mut || {
                    measured.kind(format!(
                        "command {}",
                        super::server::command_words_for_metrics(&request.command)
                    ));
                });
        drop(place);
        let status = match accepted {
            true => 200,
            false => 401,
        };
        Answer {
            read_job,
            ..Answer::new(
                status,
                "application/json",
                serde_json::to_vec(&response).unwrap_or_default(),
            )
        }
    }

    /// The command server the network API answers through.
    fn server(&self) -> super::server::Server {
        super::server::Server {
            config: self.config.clone(),
            clock: self.clock.clone(),
            lanes: self.lanes.clone(),
            shared: self.shared.clone(),
            request_timeout: self.timeout,
            response_timeout: self.timeout,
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
        // Mark all read and a removal from a shelf send no body, so need no type.
        let bare = matches!(
            target,
            writes::Target::SeenIn(_) | writes::Target::Unread(_) | writes::Target::Unshelve(_)
        ) && body.is_empty();
        let done = match json || bare {
            false => Err(writes::Refusal::new(
                415,
                "send the body as Content-Type: application/json",
            )),
            true => Store::open_configured(&self.config.get(), self.clock.clone())
                .map(|store| {
                    store
                        .with_held_tokens(self.shared.tokens.clone())
                        .with_branch_heads(super::branch_heads(self.lanes.clone()))
                })
                .map_err(writes::Refusal::from)
                .and_then(|store| {
                    let config = self.config.get();
                    let roles = config.role_names();
                    let triage = config.triage();
                    let owner = writes::By {
                        label: &by.label,
                        signed: by.signed(),
                        signed_writes: self.signed_writes(),
                    };
                    // A signed write consumes its challenge in the same write
                    // transaction as the unpark. Read the remote head before
                    // that transaction and validate the ticket again inside it.
                    let snapshot = match &target {
                        writes::Target::Unpark(id) => {
                            let ticket = writes::ticket_id(id)?;
                            let (rows, head) = store.workflow_snapshot(ticket)?;
                            Some((ticket, rows, head))
                        }
                        _ => None,
                    };
                    let store = if let Some((_, _, Some(head))) = &snapshot {
                        let head = head.clone();
                        store.with_branch_heads(std::sync::Arc::new(move |_, _| {
                            head.clone().map(|head| head.map(crate::types::CommitSha))
                        }))
                    } else {
                        store
                    };
                    by.run(&store, || {
                        if let Some((ticket, rows, _)) = &snapshot {
                            store
                                .check_workflow_snapshot(*ticket, rows, &store.events(*ticket)?)
                                .map_err(writes::not_parked)?;
                        }
                        writes::run(&store, &roles, triage, target, body, owner)
                    })
                }),
        };
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    /// `POST /api/picture` with the picture's bytes, or `DELETE`: the
    /// owner's own picture, set or cleared. The body is the file as it is,
    /// sent as `application/octet-stream`; its type is read from its bytes.
    fn picture_write(
        &self,
        by: &passkey::Admitted,
        method: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Answer {
        let bytes = content_type
            .and_then(|value| value.split(';').next())
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/octet-stream"));
        if method == "POST" && !bytes {
            return writes::Refusal::new(
                415,
                "send the picture's bytes as Content-Type: application/octet-stream",
            )
            .answer();
        }
        let done = Store::open_configured(&self.config.get(), self.clock.clone())
            .map_err(writes::Refusal::from)
            .and_then(|store| {
                by.run(&store, || {
                    let owner = crate::store::OWNER;
                    let value = match method {
                        "POST" => {
                            let set = store.set_picture(owner, body, owner)?;
                            json!({ "ok": true, "text": "Your picture is set", "picture": set.hash })
                        }
                        _ => {
                            let text = match store.clear_picture(owner, owner)? {
                                true => "Your picture is cleared",
                                false => "You had no picture",
                            };
                            json!({ "ok": true, "text": text, "picture": null })
                        }
                    };
                    Ok((value, None))
                })
            });
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    /// `GET /api/pictures/{name}?v=<hash>`: the picture's bytes as stored,
    /// to any reader [`Console::reader`] lets past; with `small=1`, its
    /// close-up's. Cached a year when `v` is the hash of what is served, so
    /// a new picture is a new address.
    fn picture(&self, request: &Request<'_>, name: &str) -> Answer {
        let small = query_of(request.target)
            .split('&')
            .any(|pair| pair == "small=1");
        let found =
            Store::open_configured(&self.config.get(), self.clock.clone()).and_then(|store| {
                match small {
                    true => store.small_picture(name),
                    false => store.picture(name),
                }
            });
        match found {
            Ok(Some(picture)) => {
                let current = query_of(request.target)
                    .split('&')
                    .any(|pair| pair.strip_prefix("v=") == Some(picture.hash.as_str()));
                let mut answer = Answer::new(200, picture.kind.mime(), picture.bytes);
                answer.inline = true;
                answer.cache = Some(match current {
                    true => "private, max-age=31536000, immutable",
                    false => "no-store",
                });
                answer
            }
            Ok(None) => Answer::error(404, true),
            Err(error) => {
                eprintln!("yardd: console /api/pictures/{{name}}: {error}");
                Answer::error(500, true)
            }
        }
    }

    /// Answer a read of the store: 200 with the value, 404 for `None`, 500
    /// when the store fails.
    fn read(
        &self,
        what: &str,
        read: impl FnOnce(&Store) -> Result<Option<Value>, crate::store::StoreError>,
    ) -> Answer {
        let value = Store::open_configured(&self.config.get(), self.clock.clone()).and_then(|s| {
            timing::mark("store open");
            read(&s)
        });
        timing::mark("read");
        match value {
            Ok(Some(value)) => Answer::json(200, &value),
            Ok(None) => Answer::error(404, true),
            Err(error) => {
                eprintln!("yardd: console {what}: {error}");
                Answer::error(500, true)
            }
        }
    }

    /// `GET /api/status`: the whole `yard status` payload, to any reader
    /// [`Console::reader`] lets past: the owner's session or a role's token.
    fn status(&self) -> Answer {
        match super::server::status(&self.config.get(), &self.clock, &self.shared) {
            Ok((value, _)) => Answer::json(200, &value),
            Err(error) => {
                eprintln!("yardd: console /api/status: {error}");
                Answer::error(500, true)
            }
        }
    }
}

/// The fixed paths [`Console::route`] reads at, beside its pattern routes;
/// every read under `/api/` wants a reader first (t-1187).
const READS: [&str; 15] = [
    "/api/system",
    "/api/settings",
    "/api/status",
    "/api/activity",
    "/api/tickets",
    "/api/roles",
    "/api/rounds",
    "/api/reports",
    "/api/reports/standing",
    "/api/needs-you",
    "/api/inbox",
    "/api/recent",
    "/api/topics",
    "/api/nav",
    "/api/search",
];

/// Whether [`Console::route`] answers anything at `/api/` path `path`, by
/// its shape alone: a write, or a read a write to which is 405.
fn routed(path: &str) -> bool {
    #[cfg(test)]
    if path == TEST_WRITE {
        return true;
    }
    writes::Target::of(path).is_some()
        || post_edits::history_id(path).is_some()
        || sessions::Route::of(path).is_some()
        || path == PICTURE
        || push::routed(path)
        || READS.contains(&path)
        || path
            .strip_prefix("/api/actions/")
            .is_some_and(|action| actions::ACTIONS.contains(&action))
        || path
            .strip_prefix("/api/tickets/")
            .is_some_and(|id| id.parse::<TicketId>().is_ok())
        || path
            .strip_prefix("/api/topics/")
            .is_some_and(|id| id.parse::<i64>().is_ok())
        || path.strip_prefix("/api/roles/").is_some_and(|rest| {
            let name = rest.strip_suffix("/activations").unwrap_or(rest);
            one_segment(name)
        })
        || path.strip_prefix("/api/direct/").is_some_and(one_segment)
        || path.strip_prefix(PICTURES).is_some_and(one_segment)
}

/// Whether `name` is one non-empty path segment.
fn one_segment(name: &str) -> bool {
    !name.is_empty() && !name.contains('/')
}

mod actions;
mod activity;
mod builds;
mod comments;
mod files;
mod fuel;
mod get;
pub(super) mod heavy;
mod http;
mod passkey;
mod phases;
mod picks;
pub(super) mod places;
mod post_edits;
mod push;
mod refs;
pub(crate) mod reports;
mod role_hosts;
mod roles;
mod rounds;
mod sessions;

#[cfg(test)]
pub(crate) fn history_cost_operations() -> Vec<&'static str> {
    get::Route::ALL.iter().map(|r| r.name()).collect()
}
mod settings;
mod system;
use system::recorded_row;
pub(crate) mod shelf;
#[cfg(test)]
use passkey::CHALLENGE_LIFE;
pub(crate) use passkey::relying_party;
mod tickets;
mod timing;
/// A ticket event's activity line, for the CLI's tests of what a command
/// records (t-1036).
#[cfg(test)]
pub(crate) use tickets::step_text;
/// Where a record puts a ticket, for the status note's running list.
#[allow(unused_imports)] // Compatibility paths for shared position labels.
pub(crate) use tickets::{doing_of, step_of};
/// A body's text before `## Done when` and under a `## <name>` heading, for
/// the store's split, which copies a parent's problem onto its slices (t-1250),
/// and for the check of a body's opening parts.
#[allow(unused_imports)] // Compatibility paths for shared markdown readers.
pub(crate) use tickets::{heading, intro, section};
pub(crate) mod topics;
mod web;
mod writes;

#[cfg(test)]
mod tests;
