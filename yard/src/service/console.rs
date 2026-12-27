//! The console over HTTP: its API, and the break-glass pages in
//! `yard/console/` (`docs/design/console-api.md`). Off unless the config has
//! `[console] listen`, which must be a loopback address until the console
//! has sign-in.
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

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::drops::tcp_peer;
use super::{Lanes, Shared};
use crate::dispatcher::host_lanes;
use crate::ports::clock::Clock;
use crate::store::Store;
use crate::types::{JobId, TicketId, Timestamp};
use places::{MAX_COMMANDS, MAX_CONNECTIONS, MAX_REQUESTS, MAX_WAITS};

/// The request line and headers together.
pub const MAX_HEAD: usize = 8 * 1024;
/// A request body.
pub const MAX_BODY: usize = 64 * 1024;

/// The enrol page's own meta tag allows inline styles and data images, and
/// the pages use inline styles; a stricter header would break them, as both
/// policies apply.
/// `frame-ancestors` works only in a header, not in the meta tag.
const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; \
                   frame-ancestors 'none'; form-action 'none'; base-uri 'none'; object-src 'none'";

/// `/`: one line saying the page moved to the Yard app, and links to the
/// break-glass pages (console-api.md, The page's end). No script.
const HOME: &str = include_str!("../../console/home.html");
/// How far back `recorded_answers` on `GET /api/system` reaches, by when
/// each answer was recorded.
const RECORDED_ANSWERS_DAYS: i64 = 30;

/// The network API: one `Request` per `POST`, with a bearer token
/// (identities.md, section 2).
pub const COMMAND: &str = "/v1/command";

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
    /// A `Cache-Control` value in place of the default.
    cache: Option<&'static str>,
    /// `Content-Disposition: inline`.
    inline: bool,
    /// A `Content-Disposition` in place of `inline`'s.
    disposition: Option<String>,
    /// A `Content-Security-Policy` in place of the console's.
    csp: Option<String>,
    /// An `X-Frame-Options` in place of `DENY`.
    frame: Option<&'static str>,
    /// `Retry-After: 1`: a cap was full, and nothing has run.
    retry: bool,
    /// A `Location`, for a 303.
    location: Option<String>,
    /// The helper job whose end this tells its own role: read once written
    /// ([`super::server::Server::delivered`]).
    read_job: Option<JobId>,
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
    /// The session's value: the `Authorization: Bearer` token when the
    /// request carries one, else the session cookie's.
    session: Option<&'a str>,
    /// `Sec-Fetch-Dest` and `Sec-Fetch-Site`: where the browser puts the
    /// answer, and whose page asked.
    fetch: (Option<&'a str>, Option<&'a str>),
    /// `X-Yard-File-Name`: an upload's name, percent-encoded UTF-8.
    file_name: Option<&'a str>,
    /// `X-Yard-Visible`: the push subscription whose console polls while
    /// in view (console-api.md, Amendment 2026-12-05 (9)).
    visible: Option<&'a str>,
    /// Whether the session came as a bearer token. Its request was not
    /// held to the `Origin` rule, and no answer to it sets a cookie.
    bearer: bool,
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
            cache: None,
            inline: false,
            disposition: None,
            csp: None,
            frame: None,
            retry: false,
            location: None,
            read_job: None,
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
        let body = value.to_string();
        // Serialising ends here, so the "write" part is the socket's alone.
        timing::mark("serialize");
        Answer::new(status, "application/json", body)
    }

    /// The coded 503 for a request over a cap.
    fn busy(detail: &str) -> Answer {
        Answer {
            retry: true,
            ..writes::Refusal::coded(503, "busy", detail).answer()
        }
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
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        403 => "Forbidden",
        409 => "Conflict",
        429 => "Too Many Requests",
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
        /// The `Authorization` header.
        authorization: Option<String>,
        /// `Sec-Fetch-Dest`, `Sec-Fetch-Site`, `X-Yard-File-Name` and
        /// `X-Yard-Visible`.
        fetch: (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ),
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
    /// A picture or file write over its body cap: the coded size refusal,
    /// its status and reason, with `rest` bytes of the body still unread;
    /// the flag is as for `Refuse`.
    TooLarge {
        status: u16,
        reason: String,
        rest: usize,
        head_only: bool,
    },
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
                    // The origin in force when the request arrives, so a reload
                    // of `console.origin` takes effect with no restart.
                    let config = us.config.get();
                    let origin = config.console.as_ref().and_then(|c| c.origin.clone());
                    let rp_id = config.console.as_ref().and_then(|c| c.rp_id.clone());
                    let names = Names::new(listen, origin.as_deref(), rp_id.as_deref());
                    us.connection(&stream, &names);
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

    fn connection(&self, stream: &TcpStream, names: &Names) {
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
        let path = target.split(['?', '#']).next().unwrap_or("");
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
                content_type.as_deref(),
                authorization.as_deref(),
                &body,
                &from,
                &mut || peer_closed(stream),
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
        if !read {
            let mut answer = Answer::error(405, api);
            answer.allow = Some("GET, HEAD");
            return answer;
        }
        // Held until the answer is built (`heavy`).
        let turn = heavy::is(path).then(|| self.shared.heavy.turn());
        if turn.is_some() {
            timing::mark("turn");
        }
        match path {
            "/" => Answer::asset("text/html; charset=utf-8", HOME),
            APP_SITE_ASSOCIATION => self.app_site_association(),
            "/enrol" => Answer::asset("text/html; charset=utf-8", ENROL),
            "/enrol.js" => Answer::asset("text/javascript; charset=utf-8", ENROL_JS),
            "/origin.js" => Answer::asset("text/javascript; charset=utf-8", ORIGIN_JS),
            "/viewer.js" => Answer::asset("text/javascript; charset=utf-8", VIEWER_JS),
            "/pause" | "/pause.js" => self.pause_page(request),
            "/api/system" => match self.system() {
                Ok(value) => {
                    timing::mark("totals");
                    Answer::json(200, &value)
                }
                Err(error) => {
                    eprintln!("yardd: console /api/system: {error}");
                    Answer::error(500, true)
                }
            },
            "/api/status" => self.status(),
            "/api/settings" => {
                let config = self.config.get();
                self.read("/api/settings", |store| {
                    settings::read(&config, store).map(Some)
                })
            }
            "/api/activity" => {
                let query = target.split('#').next().unwrap_or("");
                let query = query.split_once('?').map_or("", |(_, query)| query);
                let all = query.split('&').any(|pair| pair == "all=1");
                self.read("/api/activity", |store| {
                    activity::list(store, all).map(Some)
                })
            }
            "/api/tickets" => match tickets::Filter::parse(query_of(target)) {
                Some(filter) => self.read("/api/tickets", |store| tickets::list(store, filter)),
                None => Answer::error(400, true),
            },
            "/api/roles" => {
                let config = self.config.get();
                let names = config.role_names();
                self.read("/api/roles", |store| roles::list(store, &names).map(Some))
            }
            "/api/rounds" => {
                let query = target.split('#').next().unwrap_or("");
                let query = query.split_once('?').map_or("", |(_, query)| query);
                match rounds::days(query) {
                    Some(days) => {
                        self.read("/api/rounds", |store| rounds::report(store, days).map(Some))
                    }
                    None => Answer::error(400, true),
                }
            }
            "/api/reports" => {
                let query = query_of(target);
                let config = self.config.get();
                let repo = reports::chosen_repo(query, &config);
                match (reports::range_days(query), repo) {
                    (Some(days), Ok(repo)) => self.read("/api/reports", |store| {
                        reports::week(store, days, repo.as_deref(), &config).map(Some)
                    }),
                    _ => Answer::error(400, true),
                }
            }
            "/api/reports/standing" => {
                let config = self.config.get();
                let query = query_of(target);
                if query.is_empty() {
                    return self.read("/api/reports/standing", |store| {
                        reports::standing::list(store, &config).map(Some)
                    });
                }
                let repo = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("repo=").and_then(files::percent_decode));
                match repo {
                    Some(repo) => self.read("/api/reports/standing", |store| {
                        reports::standing::one(store, &config, &repo)
                    }),
                    None => Answer::error(404, true),
                }
            }
            "/api/needs-you" => {
                self.read("/api/needs-you", |store| topics::needs_you(store).map(Some))
            }
            "/api/search" => {
                let config = self.config.get();
                let roles = config.role_names();
                let mut unknown = None;
                let answer = self.read("/api/search", |store| {
                    match topics::search::answer(store, &roles, query_of(target))? {
                        Ok(value) => Ok(Some(value)),
                        Err(name) => {
                            unknown = Some(name);
                            Ok(Some(Value::Null))
                        }
                    }
                });
                match unknown {
                    // 400 naming the parameter whose value it does not know.
                    Some(name) => Answer::json(400, &json!({ "ok": false, "error": name })),
                    None => answer,
                }
            }
            "/api/inbox" => {
                let config = self.config.get();
                let roles = config.role_names();
                self.read("/api/inbox", |store| {
                    topics::inbox::inbox(store, &roles).map(Some)
                })
            }
            "/api/recent" => match topics::Query::parse(query_of(target)) {
                Some(query) => {
                    let config = self.config.get();
                    let roles = config.role_names();
                    self.read("/api/recent", |store| {
                        topics::recent::recent(store, &roles, query.before).map(Some)
                    })
                }
                None => Answer::error(400, true),
            },
            "/api/topics" => match topics::Query::parse(query_of(target)) {
                Some(query) => {
                    let config = self.config.get();
                    let roles = config.role_names();
                    self.read("/api/topics", |store| {
                        topics::list(store, &roles, &query).map(Some)
                    })
                }
                None => Answer::error(400, true),
            },
            "/api/general/shelf" => {
                self.read("/api/general/shelf", |store| shelf::channel(store, None))
            }
            "/api/nav" => {
                let config = self.config.get();
                let roles = config.role_names();
                let jobs = config.job_roles();
                let paused = self.shared.lock().paused;
                self.read("/api/nav", |store| {
                    topics::nav(store, &roles, &jobs, paused).map(Some)
                })
            }
            _ => {
                if let Some(route) = sessions::Route::of(path) {
                    self.sessions(request, &route, query_of(target))
                } else if let Some(id) = path.strip_prefix("/api/tickets/") {
                    match id.parse::<TicketId>() {
                        Ok(id) => {
                            let models = &self.config.get().models;
                            self.read("/api/tickets/{id}", |store| tickets::one(store, models, id))
                        }
                        Err(_) => Answer::error(404, true),
                    }
                } else if let Some(name) = path
                    .strip_prefix("/api/roles/")
                    .and_then(|rest| rest.strip_suffix("/activations"))
                {
                    let config = self.config.get();
                    let names = config.role_names();
                    match rounds::days(query_of(target)) {
                        Some(days) => self.read("/api/roles/{name}/activations", |store| {
                            roles::activations(store, &names, name, days)
                        }),
                        None => Answer::error(400, true),
                    }
                } else if let Some(slug) = path
                    .strip_prefix("/api/works/")
                    .and_then(|rest| rest.strip_suffix("/shelf"))
                    .filter(|slug| !slug.is_empty() && !slug.contains('/'))
                {
                    self.read("/api/works/{slug}/shelf", |store| {
                        shelf::channel(store, Some(slug))
                    })
                } else if let Some(name) = path.strip_prefix("/api/roles/") {
                    let config = self.config.get();
                    let names = config.role_names();
                    let jobs = config.job_roles();
                    self.read("/api/roles/{name}", |store| {
                        roles::one(store, &names, &jobs, name)
                    })
                } else if let Some(role) = path
                    .strip_prefix("/api/direct/")
                    .and_then(|rest| rest.strip_suffix("/shelf"))
                    .filter(|role| !role.is_empty() && !role.contains('/'))
                {
                    let config = self.config.get();
                    let roles = config.role_names();
                    self.read("/api/direct/{role}/shelf", |store| {
                        shelf::direct(store, &roles, role)
                    })
                } else if let Some(role) = path.strip_prefix("/api/direct/") {
                    let config = self.config.get();
                    let roles = config.role_names();
                    let before = query_of(target).split('&').find_map(|pair| {
                        pair.strip_prefix("before=")
                            .map(|value| value.parse::<i64>())
                    });
                    match before.transpose() {
                        Ok(before) => self.read("/api/direct/{role}", |store| {
                            topics::direct(store, &roles, role, before)
                        }),
                        Err(_) => Answer::error(400, true),
                    }
                } else if let Some(name) = path.strip_prefix(PICTURES) {
                    self.picture(request, name)
                } else if let Some(id) = path.strip_prefix(VIEWER) {
                    self.viewer(request, id)
                } else if let Some(id) = post_edits::history_id(path) {
                    self.read("/api/posts/{id}/history", |store| {
                        post_edits::history(store, id)
                    })
                } else if let Some(id) = path.strip_prefix("/api/topics/") {
                    let config = self.config.get();
                    let roles = config.role_names();
                    match id.parse::<i64>() {
                        Ok(id) => self.read("/api/topics/{id}", |store| {
                            let query = query_of(target);
                            match topics::one(store, &roles, id)? {
                                // With `q`, the posts that match it (console-api.md, Search).
                                Some(value)
                                    if query.split('&').any(|pair| pair.starts_with("q=")) =>
                                {
                                    let words = topics::search::words_in(query);
                                    topics::search::with_matches(store, value, &words).map(Some)
                                }
                                value => Ok(value),
                            }
                        }),
                        Err(_) => Answer::error(404, true),
                    }
                } else {
                    Answer::error(404, api)
                }
            }
        }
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
        content_type: Option<&str>,
        authorization: Option<&str>,
        body: &[u8],
        from: &str,
        gone: &mut dyn FnMut() -> bool,
    ) -> Answer {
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
            self.server().answer_bearer(&request, bearer, from, gone);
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
                    let limits = config.summary_limits();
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
                        writes::run(&store, &roles, triage, target, body, owner, limits)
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
    /// to any reader [`Console::reader`] lets past. Cached a year when `v`
    /// is its hash, so a new picture is a new address.
    fn picture(&self, request: &Request<'_>, name: &str) -> Answer {
        let found = Store::open_configured(&self.config.get(), self.clock.clone())
            .and_then(|store| store.picture(name));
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

    /// The system table of the console API, from slots, claims and memory.
    pub fn system(&self) -> Result<Value, crate::store::StoreError> {
        let config = self.config.get();
        let store = Store::open_configured(&config, self.clock.clone())?;
        timing::mark("store open");
        self.system_from_store(config, store)
    }

    /// Assemble the system response using the store opened for this request.
    fn system_from_store(
        &self,
        config: Arc<crate::config::Config>,
        store: Store,
    ) -> Result<Value, crate::store::StoreError> {
        let state = self.shared.lock().clone();
        timing::mark("state lock");
        let run = store.yardd_run_now()?;
        let up_since = run.as_ref().map(|run| run.started_at.0);
        // A running job that started longer ago than `console.stuck_minutes`
        // in force counts as stuck.
        let stuck_minutes = crate::settings::in_force(&config, &store)?.stuck_minutes();
        let stuck_ms = i64::from(stuck_minutes) * 60 * 1000;
        // Tickets waiting on each host, by what refused them: each ticket
        // has at most one open row, so a row is a ticket.
        let mut waits_on: std::collections::BTreeMap<(String, &str), usize> =
            std::collections::BTreeMap::new();
        let mut ready_any_lane = 0usize;
        for wait in store.open_waits()? {
            if wait.host.is_none()
                && matches!(wait.reason.as_str(), "lane_cap" | "job_cap" | "outranked")
            {
                ready_any_lane += 1;
            }
            let resource = match wait.reason.as_str() {
                "lane_cap" => "lanes",
                "build_slot" => "builds",
                "job_cap" => "jobs",
                _ => continue,
            };
            if let Some(host) = wait.host {
                *waits_on.entry((host, resource)).or_default() += 1;
            }
        }
        let held_on = |host: &str, resource: &str| {
            waits_on
                .get(&(host.to_string(), resource))
                .copied()
                .unwrap_or(0)
        };
        let workers = &self.shared.workers;
        let open = store.open_conditions()?;
        timing::mark("settings and waits");
        let mut hosts = Vec::new();
        let mut running = Vec::new();
        // Each host's build slots and slot directories, for `repo_hosts`.
        let mut host_builds = std::collections::BTreeMap::new();
        let mut host_dirs = std::collections::BTreeMap::new();
        for name in config.hosts.keys() {
            let caps = crate::dispatcher::caps(&store, &config, &self.shared, name)?;
            let jobs =
                crate::dispatcher::job_caps(&store, &config, &self.shared, name, caps.lanes)?;
            let slots = self.shared.slots(name);
            let builds_busy = slots.in_use();
            host_builds.insert(name.clone(), caps.builds);
            host_dirs.insert(
                name.clone(),
                super::slot::slot_dirs(&config, &self.shared, name),
            );
            let guards = slots.gauges_json();
            let connected = crate::dispatcher::connected(&config, &self.shared, name);
            // A host inside yardd is connected while yardd runs and runs
            // yardd's own version; a worker's is what it last sent.
            let (since, worker) = match config.remote(name) {
                false => (
                    up_since,
                    json!({
                        "version": crate::worker::protocol::VERSION,
                        "build": crate::worker::protocol::BUILD,
                        "refused": null,
                        "threads": crate::config::Host::test_threads_of(&config, name),
                    }),
                ),
                true => (
                    match connected {
                        true => workers.connected_since(name),
                        // After a restart of yardd the store has the last.
                        false => match workers.down_since(name) {
                            Some(at) => Some(at),
                            None => store.host_worker(name)?.and_then(|kept| kept.down_at),
                        },
                    },
                    match workers.sent(name) {
                        // The build its register named, and
                        // why yardd refused it, if it did (t-719).
                        Some(sent) => json!({
                            "version": sent.version,
                            "build": sent.build,
                            "refused": sent.refused,
                            "threads": sent.threads,
                        }),
                        // After a restart the store keeps the version alone.
                        None => store.host_worker(name)?.map_or(Value::Null, |kept| {
                            json!({
                                "version": kept.version,
                                "build": null,
                                "refused": null,
                                "threads": kept.threads,
                            })
                        }),
                    },
                ),
            };
            let lanes = host_lanes(&store, &config, &self.shared, name)?;
            // The host's CPU pressure over the window (repos.md, Amendment
            // 2026-12-12); null with no sample, as on macOS.
            let cpu_since =
                Timestamp(self.clock.now().0 - crate::store::CPU_READING_DAYS * 86_400_000);
            let cpu_pressure = store.cpu_pressure(name, cpu_since)?.map_or(
                Value::Null,
                |read| json!({"median": read.median, "p90": read.p90, "samples": read.samples}),
            );
            // What runs: each ticket taking a lane here or waiting on GitHub's
            // checks without one, parked ones left out.
            for ticket in lanes.taking.iter().chain(&lanes.released) {
                running.push(tickets::running(
                    &store,
                    *ticket,
                    name,
                    Timestamp(self.clock.now().0 - stuck_ms),
                )?);
            }
            hosts.push(json!({
                "name": name,
                "lanes": caps.lanes,
                "lanes_busy": lanes.taking.len(),
                "lanes_held_parked": lanes.held_parked.len(),
                "lanes_released": lanes.released.len(),
                "builds": caps.builds,
                "builds_busy": builds_busy,
                "gauges": guards["gauges"],
                "past": guards["past"],
                "cpu_pressure": cpu_pressure,
                "connected": connected,
                "since": since,
                "jobs": jobs.cap,
                "jobs_busy": slots.jobs_in_use(),
                "waiting": {
                    "lanes": held_on(name, "lanes"),
                    "builds": held_on(name, "builds"),
                    "jobs": held_on(name, "jobs"),
                },
                "worker": worker,
                "worker_token": match config.remote(name) {
                    true => super::workers::TokenState::json(super::workers::token_state(&store, name)?),
                    false => Value::Null,
                },
                // What its open `host:<name>:serves_none` names (D-820-1).
                "serves_none": open.iter()
                    .find(|o| o.name == crate::store::serves_none_condition(name))
                    .map(|o| o.detail.clone()),
            }));
        }
        // A review worker yardd refused is not connected, and System says why
        // (t-719). One that is connected, or never refused, is not listed.
        let review = crate::store::REVIEW_WORKER;
        if let Some(sent) = workers.sent(review).filter(|sent| sent.refused.is_some())
            && workers.get(review).is_none()
        {
            {
                hosts.push(json!({
                    "name": review,
                    "lanes": 0,
                    "lanes_busy": 0,
                    "lanes_held_parked": 0,
                    "lanes_released": 0,
                    "builds": 0,
                    "builds_busy": 0,
                    "past": [],
                    "connected": false,
                    "since": workers.down_since(review),
                    "jobs": 0,
                    "jobs_busy": 0,
                    "waiting": {"lanes": 0, "builds": 0, "jobs": 0},
                    "worker": {
                        "version": sent.version,
                        "build": sent.build,
                        "refused": sent.refused,
                        "threads": sent.threads,
                    },
                    "worker_token": null,
                }));
            }
        }
        timing::mark("hosts");
        let roles = config.role_names();
        let silent: Vec<Value> = store
            .silent(&roles, config.silent_minutes())?
            .into_iter()
            .map(|silent| json!({"role": silent.role, "since": silent.since.0}))
            .collect();
        timing::mark("silent");
        let mains: Vec<Value> = self
            .config
            .get()
            .repos
            .iter()
            .map(|(repo, settings)| {
                // A red main holds merges only: work goes on. A red release
                // run holds them too (order.md, Amendment 2026-12-09). A
                // repo may keep merging through a red main (Amendment
                // 2026-12-12).
                let release = state.release_red(repo).is_some();
                let (state, note) = match (state.red.contains(repo), release) {
                    (true, false) if !settings.red_main_holds_merges => {
                        ("red", Some("main is red; merges are not held"))
                    }
                    (true, false) => ("red", Some("main is red, so merges are held")),
                    (true, true) => (
                        "red",
                        Some("main is red and the release run is red, so merges are held"),
                    ),
                    (false, true) => ("green", Some("the release run is red, so merges are held")),
                    (false, false) => ("green", None),
                };
                let name = repo.rsplit('/').next().unwrap_or(repo);
                json!({ "repo": name, "state": state, "note": note })
            })
            .collect();
        // Newest first by creation time; the id breaks a tie, so a clock that stepped back does not reorder them.
        let mut credentials = store.owner_credentials()?;
        credentials.sort_by_key(|c| std::cmp::Reverse((c.created_at.0, c.id)));
        let passkeys: Vec<Value> = credentials
            .iter()
            .map(|credential| {
                json!({
                    "id": credential.id,
                    "label": credential.label,
                    "kind": passkey::kind(&credential.passkey),
                    "created_at": credential.created_at.0,
                    "last_used_at": credential.last_used_at.map(|at| at.0),
                })
            })
            .collect();
        timing::mark("mains and passkeys");
        let since = Timestamp(self.clock.now().0 - RECORDED_ANSWERS_DAYS * 86_400_000);
        let recorded_answers: Vec<Value> = store
            .recorded_answers(since)?
            .iter()
            .map(recorded_row)
            .collect();
        timing::mark("recorded answers");
        let conditions: Vec<Value> = store
            .open_conditions()?
            .into_iter()
            .map(|open| {
                json!({
                    "name": open.name,
                    "role": open.role,
                    "since": open.since.0,
                    "tickets": open.tickets,
                    "alerted": open.alerted,
                    "detail": open.detail,
                })
            })
            .collect();
        let mut trouble: Vec<Value> = store
            .unstarted()?
            .into_iter()
            .map(|unstarted| {
                json!({
                    "kind": "unstarted",
                    "role": unstarted.role,
                    "count": unstarted.count,
                    "since": unstarted.since.0,
                    "topic": null,
                })
            })
            .collect();
        // A thread the owner started for triage, still unplaced and untagged
        // an hour on: one entry per thread, derived, so it opens nothing and
        // leaves once the thread is placed or a role is tagged (D-125-1).
        trouble.extend(store.untriaged()?.into_iter().map(|untriaged| {
            json!({
                "kind": "untriaged",
                "role": config.triage(),
                "count": 1,
                "since": untriaged.since.0,
                "topic": untriaged.topic,
            })
        }));
        // Devices whose notifications are failing: one line while any is
        // (console-api.md, Amendment 2026-12-05 (9)).
        let failing: Vec<_> = store
            .push_devices()?
            .into_iter()
            .filter_map(|device| device.failing_since)
            .collect();
        if let Some(since) = failing.iter().min() {
            trouble.push(json!({
                "kind": "push",
                "role": null,
                "count": failing.len(),
                "since": since.0,
                "topic": null,
            }));
        }
        // The nightly push: a destination whose last push failed, from that
        // failure, and no push that worked anywhere in 25 hours (contracts.md,
        // the store, "Off-host push").
        let destinations = &config.service.backup_push;
        let pushes = store.backup_pushes(destinations)?;
        let now = self.clock.now();
        let pushed = super::backup_push::trouble(&pushes, destinations, now);
        if let Some((count, since)) = pushed.failing {
            trouble.push(json!({
                "kind": "backup_push",
                "role": null,
                "count": count,
                "since": since.0,
                "topic": null,
            }));
        }
        if let Some(since) = pushed.stale {
            trouble.push(json!({
                "kind": "backup_push_stale",
                "role": null,
                "count": 1,
                "since": since.0,
                "topic": null,
            }));
        }
        let nightly = super::backup_push::nightly(&pushes, destinations);
        timing::mark("conditions and trouble");
        // Each figure below is marked on its own, so the slow-read log names
        // the part a slow `GET /api/system` spent its time in (t-1189).
        let repo_hosts = builds::repo_hosts(&store, &host_builds, &host_dirs)?;
        timing::mark("repo hosts");
        let merging = tickets::merging(&store)?;
        timing::mark("merging");
        let stuck = store.jobs_running_since(Timestamp(self.clock.now().0 - stuck_ms))?;
        let waiting = tickets::waiting(&store)?;
        timing::mark("stuck and waiting");
        let quota = fuel::quota(&store)?;
        timing::mark("quota");
        let models = rounds::models(&store)?;
        timing::mark("models");
        let roles_running = topics::roles_running(&store)?;
        timing::mark("roles running");
        let draining = match store.deploy()? {
            Some(deploy) if deploy.step == crate::store::DeployStep::Drain => {
                json!({"jobs": store.jobs_a_drain_waits_for()?})
            }
            _ => Value::Null,
        };
        timing::mark("draining");
        let backup_at = newest_backup(&config.service.backup_dir).map(|at| at.0);
        let db_bytes = store.db_bytes()?;
        timing::mark("backup and size");
        Ok(json!({
            "hosts": hosts,
            "repo_hosts": repo_hosts,
            "launching": {
                "on": !state.paused,
                "paused_by": if state.paused { state.paused_by.clone() } else { None },
                "reason": state.pause_reason,
                "since": state.paused_since.map(|at| at.0),
            },
            "paused_repos": state.paused_repos_json(),
            "merging": merging,
            "stuck": stuck,
            "waiting": waiting,
            "ready_any_lane": ready_any_lane,
            "mains": mains,
            "conditions": conditions,
            "quota": quota,
            "models": models,
            "backup": {
                "last_at": backup_at,
                "target": "a directory on the yardd host",
                "nightly_at": nightly.at.map(|at| at.0),
                "nightly_ok": nightly.ok,
            },
            "passkeys": passkeys,
            "recorded_answers": recorded_answers,
            "trouble": trouble,
            "running": running,
            "roles_running": roles_running,
            "version": crate::worker::protocol::VERSION,
            "up_since": up_since,
            "deployed": run.map_or(Value::Null, |run| json!({"at": run.deployed_at.0})),
            "draining": draining,
            "db_bytes": db_bytes,
            "silent": silent,
            "start_command": config.start_command(),
        }))
    }
}

/// The token of an `Authorization: Bearer` header, blank when it names
/// none; `None` for no header or another scheme.
fn bearer(authorization: Option<&str>) -> Option<&str> {
    let value = authorization?;
    let (scheme, token) = value.split_once(' ').unwrap_or((value, ""));
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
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

/// One recorded answer as `GET /api/system`'s and `GET /api/needs-you`'s
/// `recorded_answers` give it: what a confirm card draws.
fn recorded_row(answer: &crate::store::SessionAnswer) -> Value {
    let (decision, record) = (&answer.decision, &answer.record);
    json!({
        "decision": decision.name(),
        "text": decision.text,
        "role": decision.recorded_by,
        "said_at": decision.said_at.map(|at| at.0),
        "recorded_at": decision.at.0,
        "topic": decision.topic,
        "retracted": decision.retracted_at.is_some(),
        "holds": answer.state == crate::store::LifeState::Holds,
        "asked": record.asked,
        "covers": record.covers,
        "life": record.life.word(),
        "until": record.until.map(|at| at.0),
        "ends_when": record.ends_when,
        "keep_list": record.keep_list.map(|item| item.word()),
        "state": answer.state.word(),
        "for": record.for_roles,
    })
}

/// The query string of a request target: what follows `?`, before `#`.
fn query_of(target: &str) -> &str {
    let target = target.split('#').next().unwrap_or("");
    target.split_once('?').map_or("", |(_, query)| query)
}

/// The time of the newest hourly copy in `dir`, `yard-<ms>.db.zst` or one
/// from before zstd, `yard-<ms>.db.gz` or `yard-<ms>.db`.
fn newest_backup(dir: &Path) -> Option<Timestamp> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| crate::store::hourly_copy_time(entry.ok()?.file_name().to_str()?))
        .max()
        .map(Timestamp)
}

/// The names a request may give the console: `host[:port]` for `Host`, and
/// `scheme://host[:port]` for `Origin`, all lower case. `association` are
/// the further `Host` values taken for the app association file alone: the
/// `rp_id` host bare and on port 443.
struct Names {
    hosts: Vec<String>,
    origins: Vec<String>,
    association: Vec<String>,
}

impl Names {
    fn new(listen: SocketAddr, origin: Option<&str>, rp_id: Option<&str>) -> Names {
        let mut hosts = vec![listen.to_string(), format!("localhost:{}", listen.port())];
        let mut origins: Vec<String> = hosts.iter().map(|host| format!("http://{host}")).collect();
        if let Some((origin, host)) = origin.and_then(crate::config::canonical_origin) {
            hosts.push(host);
            origins.push(origin);
        }
        let association = rp_id
            .map(str::to_ascii_lowercase)
            .map(|rp_id| vec![format!("{rp_id}:443"), rp_id])
            .unwrap_or_default();
        Names {
            hosts,
            origins,
            association,
        }
    }
}

/// Whether the client has closed its end: the request is read, so any
/// further read that returns nothing, or fails, means it left.
fn peer_closed(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return true;
    }
    let mut byte = [0_u8; 1];
    let closed = match (&*stream).read(&mut byte) {
        Ok(0) => true,
        Ok(_) => false,
        Err(error) => !matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ),
    };
    let _ = stream.set_nonblocking(false);
    closed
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
fn read_request(stream: &mut impl Read, file_max: impl FnOnce() -> u64) -> Incoming {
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
    let mut authorization = None;
    let (mut fetch_dest, mut fetch_site, mut file_name) = (None, None, None);
    let mut visible = None;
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
        } else if name.eq_ignore_ascii_case("authorization") {
            if authorization.replace(value.to_string()).is_some() {
                return refuse(400, &head);
            }
        } else if name.eq_ignore_ascii_case("sec-fetch-dest") {
            fetch_dest = Some(value.to_ascii_lowercase());
        } else if name.eq_ignore_ascii_case("sec-fetch-site") {
            fetch_site = Some(value.to_ascii_lowercase());
        } else if name.eq_ignore_ascii_case("x-yard-file-name") {
            file_name = Some(value.to_string());
        } else if name.eq_ignore_ascii_case(push::VISIBLE_HEADER) {
            visible = Some(value.to_string());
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
    // A command carries a ticket body, as large as the socket takes.
    // A picture write is taken to `PICTURE_READ_MAX`; over that it gets the
    // size refusal a picture over 512 KB gets, the rest of the body unread.
    let route = target.split(['?', '#']).next();
    // An upload is taken to `[console] file_max_bytes`, and over it gets
    // 413 `size`; a blocked-load report to 4 KB.
    let max = match route {
        Some(COMMAND) => super::server::MAX_REQUEST as usize,
        Some(PICTURE) => PICTURE_READ_MAX,
        Some(FILES) => usize::try_from(file_max()).unwrap_or(usize::MAX),
        Some(FILES_BLOCKED) => BLOCKED_MAX,
        _ => MAX_BODY,
    };
    if body > max {
        let too_large = |status: u16, reason: String| Incoming::TooLarge {
            status,
            reason,
            rest: body.saturating_sub(already),
            head_only: head.starts_with(b"HEAD "),
        };
        match route {
            Some(PICTURE) => return too_large(400, crate::store::picture_too_large(body)),
            Some(FILES) => {
                return too_large(
                    413,
                    format!(
                        "the file is {} KB; the most is {} KB",
                        body.div_ceil(1000),
                        max / 1000
                    ),
                );
            }
            Some(FILES_BLOCKED) => {
                return too_large(413, format!("a report is at most {BLOCKED_MAX} bytes"));
            }
            _ => return refuse(413, &head),
        }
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
        authorization,
        fetch: (fetch_dest, fetch_site, file_name, visible),
        start,
        rest: body.saturating_sub(already),
        host,
        origin,
    }
}

/// Why [`read_request`] refused a head with `status`, for the drop log.
fn refused_head(status: u16) -> String {
    match status {
        431 => format!("its request head is over {MAX_HEAD} bytes"),
        413 => "its body is over the limit for its path".to_string(),
        _ => "its request head is malformed".to_string(),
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
         Content-Security-Policy: {}\r\nX-Content-Type-Options: nosniff\r\n\
         X-Frame-Options: {}\r\nReferrer-Policy: no-referrer\r\n",
        answer.status,
        reason(answer.status),
        answer.content_type,
        answer.body.len(),
        answer.csp.as_deref().unwrap_or(CSP),
        answer.frame.unwrap_or("DENY"),
    );
    if let Some(cache) = answer.cache {
        out += &format!("Cache-Control: {cache}\r\n");
    } else if api {
        out += "Cache-Control: no-store\r\n";
    } else if answer.revalidate {
        out += "Cache-Control: no-cache\r\n";
    }
    if let Some(allow) = answer.allow {
        out += &format!("Allow: {allow}\r\n");
    }
    if let Some(disposition) = &answer.disposition {
        out += &format!("Content-Disposition: {disposition}\r\n");
    } else if answer.inline {
        out += "Content-Disposition: inline\r\n";
    }
    if answer.retry {
        out += "Retry-After: 1\r\n";
    }
    if let Some(location) = &answer.location {
        out += &format!("Location: {location}\r\n");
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

mod actions;
mod activity;
mod builds;
mod files;
mod fuel;
pub(super) mod heavy;
mod passkey;
mod phases;
pub(super) mod places;
mod post_edits;
mod push;
mod refs;
pub(crate) mod reports;
mod roles;
mod rounds;
mod sessions;
mod settings;
pub(crate) mod shelf;
#[cfg(test)]
use passkey::CHALLENGE_LIFE;
pub use passkey::relying_party;
mod tickets;
mod timing;
/// A ticket event's activity line, for the CLI's tests of what a command
/// records (t-1036).
#[cfg(test)]
pub(crate) use tickets::step_text;
/// Where a record puts a ticket, for the status note's running list.
pub(crate) use tickets::{doing_of, step_of};
/// A body's text before `## Done when` and under a `## <name>` heading, for
/// the store's split, which copies a parent's problem onto its slices (t-1250),
/// and for the check of a body's opening parts.
pub(crate) use tickets::{heading, intro, section};
pub(crate) mod topics;
mod writes;

#[cfg(test)]
mod tests;
