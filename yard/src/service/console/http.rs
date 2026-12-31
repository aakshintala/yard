//! HTTP request parsing, connection timing and response serialization for the console.
//! Edit this module for HTTP plumbing; routes and server orchestration stay in the parent.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{BLOCKED_MAX, COMMAND, CSP, FILES, FILES_BLOCKED, PICTURE, PICTURE_READ_MAX};
use super::{passkey, push, timing, writes};
use crate::types::JobId;

/// The request line and headers together.
pub(crate) const MAX_HEAD: usize = 8 * 1024;
/// A request body.
pub(crate) const MAX_BODY: usize = 64 * 1024;

pub(super) struct Answer {
    pub(super) status: u16,
    pub(super) content_type: &'static str,
    pub(super) body: Vec<u8>,
    /// The methods a 405 names in `Allow`.
    pub(super) allow: Option<&'static str>,
    /// A `Set-Cookie` value.
    pub(super) cookie: Option<String>,
    /// A page or script the browser must revalidate (`Cache-Control: no-cache`).
    pub(super) revalidate: bool,
    /// A `Cache-Control` value in place of the default.
    pub(super) cache: Option<&'static str>,
    /// `Content-Disposition: inline`.
    pub(super) inline: bool,
    /// A `Content-Disposition` in place of `inline`'s.
    pub(super) disposition: Option<String>,
    /// A `Content-Security-Policy` in place of the console's.
    pub(super) csp: Option<String>,
    /// An `X-Frame-Options` in place of `DENY`.
    pub(super) frame: Option<&'static str>,
    /// `Connection-Allowlist: ()`: a browser that knows it opens no
    /// connection for the document, not even one its policy misses.
    pub(super) no_connections: bool,
    /// `Retry-After: 1`: a cap was full, and nothing has run.
    pub(super) retry: bool,
    /// A `Location`, for a 303.
    pub(super) location: Option<String>,
    /// The helper job whose end this tells its own role: read once written
    /// ([`super::super::server::Server::delivered`]).
    pub(super) read_job: Option<JobId>,
}

/// A request read whole, as the routes see it.
pub(super) struct Request<'a> {
    pub(super) method: &'a str,
    /// The path: the target without its query.
    pub(super) path: &'a str,
    /// The request target, query included.
    pub(super) target: &'a str,
    pub(super) content_type: Option<&'a str>,
    /// The `X-Yard-Assertion` header: the passkey assertion of a write.
    pub(super) assertion: Option<&'a str>,
    /// The `X-Yard-Challenge` header: the one-use challenge of a write made
    /// with `[console] signed_writes` off.
    pub(super) challenge: Option<&'a str>,
    /// The session's value: the `Authorization: Bearer` token when the
    /// request carries one, else the session cookie's.
    pub(super) session: Option<&'a str>,
    /// `Sec-Fetch-Dest` and `Sec-Fetch-Site`: where the browser puts the
    /// answer, and whose page asked.
    pub(super) fetch: (Option<&'a str>, Option<&'a str>),
    /// `X-Yard-File-Name`: an upload's name, percent-encoded UTF-8.
    pub(super) file_name: Option<&'a str>,
    /// `X-Yard-Visible`: the push subscription whose console polls while
    /// in view (console-api.md, Amendment 2026-12-05 (9)).
    pub(super) visible: Option<&'a str>,
    /// Whether the session came as a bearer token. Its request was not
    /// held to the `Origin` rule, and no answer to it sets a cookie.
    pub(super) bearer: bool,
    /// The `Host` header, one of the names the console answers to.
    pub(super) host: Option<&'a str>,
    pub(super) body: &'a [u8],
}

impl Answer {
    pub(super) fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Answer {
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
            no_connections: false,
            retry: false,
            location: None,
            read_job: None,
        }
    }

    /// A console page or file: the browser revalidates it, so a rebuilt yardd's script
    /// reaches an open browser.
    pub(super) fn asset(content_type: &'static str, body: impl Into<Vec<u8>>) -> Answer {
        Answer {
            revalidate: true,
            ..Answer::new(200, content_type, body)
        }
    }

    pub(super) fn json(status: u16, value: &Value) -> Answer {
        let body = value.to_string();
        // Serialising ends here, so the "write" part is the socket's alone.
        timing::mark("serialize");
        Answer::new(status, "application/json", body)
    }

    /// The coded 503 for a request over a cap.
    pub(super) fn busy(detail: &str) -> Answer {
        Answer {
            retry: true,
            ..writes::Refusal::coded(503, "busy", detail).answer()
        }
    }

    pub(super) fn error(status: u16, api: bool) -> Answer {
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
pub(super) enum Incoming {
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

/// The token of an `Authorization: Bearer` header, blank when it names
/// none; `None` for no header or another scheme.
pub(super) fn bearer(authorization: Option<&str>) -> Option<&str> {
    let value = authorization?;
    let (scheme, token) = value.split_once(' ').unwrap_or((value, ""));
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(token.trim())
}

/// The query string of a request target: what follows `?`, before `#`.
pub(super) fn query_of(target: &str) -> &str {
    let target = target.split('#').next().unwrap_or("");
    target.split_once('?').map_or("", |(_, query)| query)
}

/// The names a request may give the console: `host[:port]` for `Host`, and
/// `scheme://host[:port]` for `Origin`, all lower case. `association` are
/// the further `Host` values taken for the app association file alone: the
/// `rp_id` host bare and on port 443.
pub(super) struct Names {
    pub(super) hosts: Vec<String>,
    pub(super) origins: Vec<String>,
    pub(super) association: Vec<String>,
}

impl Names {
    pub(super) fn new(listen: SocketAddr, origin: Option<&str>, rp_id: Option<&str>) -> Names {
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
pub(super) fn peer_closed(stream: &TcpStream) -> bool {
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
pub(super) struct Timed<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl<'a> Timed<'a> {
    pub(super) fn new(stream: &'a TcpStream, timeout: Duration) -> Timed<'a> {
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
pub(super) fn read_request(stream: &mut impl Read, file_max: impl FnOnce() -> u64) -> Incoming {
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
        Some(COMMAND) => super::super::server::MAX_REQUEST as usize,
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
pub(super) fn refused_head(status: u16) -> String {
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

pub(super) fn write(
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
    if answer.no_connections {
        out += "Connection-Allowlist: ()\r\n";
    }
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
