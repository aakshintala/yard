//! The console over HTTP: the page in `yard/console/` and its API
//! (`docs/design/console-api.md`). Off unless the config has
//! `[console] listen`, which must be a loopback address until the console
//! has sign-in.
//!
//! One thread per connection, at most [`MAX_CONNECTIONS`]; a connection over
//! the cap is closed unanswered. One request per connection, answered with
//! `Connection: close`. `GET` and `HEAD` read. Every other method under
//! `/api/` is a write and runs only past [`Console::guard`], which wants the
//! owner's passkey assertion over that request ([`passkey`]).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use super::{Shared, holder};
use crate::config::Config;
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
const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'";

const INDEX: &str = include_str!("../../console/index.html");
const APP_JS: &str = include_str!("../../console/app.js");
const APP_CSS: &str = include_str!("../../console/app.css");
/// A write route only the tests have: it answers with the passkey's label.
#[cfg(test)]
const TEST_WRITE: &str = "/api/test/write";

const ENROL: &str = include_str!("../../console/enrol.html");
const ENROL_JS: &str = include_str!("../../console/enrol.js");

pub struct Console {
    pub config: Config,
    pub clock: Arc<dyn Clock>,
    pub shared: Arc<Shared>,
    /// How long a client may take to send its request, and to read the answer.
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
}

impl Answer {
    fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Answer {
        Answer {
            status,
            content_type,
            body: body.into(),
            allow: None,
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
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

/// What reading a request came to.
enum Incoming {
    Request {
        method: String,
        target: String,
        content_type: Option<String>,
        /// The `X-Yard-Assertion` header: the passkey assertion of a write.
        assertion: Option<String>,
        /// The body's bytes that came with the head.
        start: Vec<u8>,
        /// The body's bytes still to read.
        rest: usize,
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
            let (console, open) = (console.clone(), open.clone());
            std::thread::spawn(move || {
                console.connection(stream);
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    }

    fn connection(&self, mut stream: TcpStream) {
        let timeout = Some(self.timeout);
        if stream.set_read_timeout(timeout).is_err() || stream.set_write_timeout(timeout).is_err() {
            return;
        }
        let (method, target, content_type, assertion, mut body, rest) =
            match read_request(&mut stream) {
                Incoming::Request {
                    method,
                    target,
                    content_type,
                    assertion,
                    start,
                    rest,
                } => (method, target, content_type, assertion, start, rest),
                Incoming::Refuse(status, head_only) => {
                    // The path may not be known, so every refusal is `no-store`.
                    let _ = write(&mut stream, &Answer::error(status, true), head_only, true);
                    return;
                }
                Incoming::Drop => return,
            };
        // Read the whole body, also when no endpoint takes it, so closing
        // does not reset the connection before the client reads the answer.
        if (&stream).take(rest as u64).read_to_end(&mut body).is_err() {
            return;
        }
        let path = target.split(['?', '#']).next().unwrap_or("");
        let api = path.starts_with("/api/") || path.starts_with("/auth/");
        let answer = self.route(
            &method,
            path,
            &target,
            content_type.as_deref(),
            assertion.as_deref(),
            &body,
        );
        let _ = write(&mut stream, &answer, method == "HEAD", api);
    }

    fn route(
        &self,
        method: &str,
        path: &str,
        target: &str,
        content_type: Option<&str>,
        assertion: Option<&str>,
        body: &[u8],
    ) -> Answer {
        let api = path.starts_with("/api/");
        let read = method == "GET" || method == "HEAD";
        // Every write passes here before anything else about it is looked
        // at: its target, its route, its content type.
        let by = match api && !read {
            true => match self.guard(method, target, body, assertion) {
                Ok(by) => Some(by),
                Err(refusal) => return refusal.answer(),
            },
            false => None,
        };
        if !target.starts_with('/') || target.contains("..") {
            return Answer::error(400, api);
        }
        if let Some(route) = path.strip_prefix("/auth/") {
            return self.auth(method, route, content_type, body);
        }
        #[cfg(test)]
        if let Some(by) = &by
            && path == TEST_WRITE
        {
            return Answer::json(200, &json!({ "ok": true, "by": by.label }));
        }
        let _ = by;
        if !read {
            let mut answer = Answer::error(405, api);
            answer.allow = Some("GET, HEAD");
            return answer;
        }
        match path {
            "/" => Answer::new(200, "text/html; charset=utf-8", INDEX),
            "/app.js" => Answer::new(200, "text/javascript; charset=utf-8", APP_JS),
            "/app.css" => Answer::new(200, "text/css; charset=utf-8", APP_CSS),
            "/enrol" => Answer::new(200, "text/html; charset=utf-8", ENROL),
            "/enrol.js" => Answer::new(200, "text/javascript; charset=utf-8", ENROL_JS),
            "/api/system" => match self.system() {
                Ok(value) => Answer::json(200, &value),
                Err(error) => {
                    eprintln!("yardd: console /api/system: {error}");
                    Answer::error(500, true)
                }
            },
            "/api/activity" => self.read("/api/activity", |store| activity::list(store).map(Some)),
            "/api/tickets" => self.read("/api/tickets", |store| tickets::list(store).map(Some)),
            "/api/roles" => self.read("/api/roles", |store| roles::list(store).map(Some)),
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
                    self.read("/api/roles/{name}", |store| roles::one(store, name))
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

    /// Answer a read of the store: 200 with the value, 404 for `None`, 500
    /// when the store fails.
    fn read(
        &self,
        what: &str,
        read: impl FnOnce(&Store) -> Result<Option<Value>, crate::store::StoreError>,
    ) -> Answer {
        let value = Store::open(&self.config.database, self.clock.clone()).and_then(|s| read(&s));
        match value {
            Ok(Some(value)) => Answer::json(200, &value),
            Ok(None) => Answer::error(404, true),
            Err(error) => {
                eprintln!("yardd: console {what}: {error}");
                Answer::error(500, true)
            }
        }
    }

    /// The system table of the console API, from slots, claims and memory.
    pub fn system(&self) -> Result<Value, crate::store::StoreError> {
        let store = Store::open(&self.config.database, self.clock.clone())?;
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
            hosts.push(json!({
                "name": name,
                "lanes": caps.lanes,
                "lanes_busy": store.held_by(&holder(name))?.len(),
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
        Ok(json!({
            "hosts": hosts,
            "launching": {
                "on": !state.paused,
                "paused_by": if state.paused { Some("owner") } else { None },
            },
            "mains": mains,
            "quota": [],
            "backup": {
                "last_at": newest_backup(&self.config.service.backup_dir).map(|at| at.0),
                "target": "a directory on the yardd host",
                "nightly_at": null,
                "nightly_ok": null,
            },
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

/// Read the request line and headers, and the body's length.
fn read_request(stream: &mut TcpStream) -> Incoming {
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
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            // The app sends a length, so no chunked reader.
            return refuse(400, &head);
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
        start,
        rest: body.saturating_sub(already),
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
    stream: &mut TcpStream,
    answer: &Answer,
    head_only: bool,
    api: bool,
) -> std::io::Result<()> {
    let mut out = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\
         Content-Security-Policy: {CSP}\r\nX-Content-Type-Options: nosniff\r\n",
        answer.status,
        reason(answer.status),
        answer.content_type,
        answer.body.len(),
    );
    if api {
        out += "Cache-Control: no-store\r\n";
    }
    if let Some(allow) = answer.allow {
        out += &format!("Allow: {allow}\r\n");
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

#[cfg(test)]
mod tests;
