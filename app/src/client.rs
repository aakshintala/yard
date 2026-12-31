//! Reads from the console (`console-api.md`), behind one seam: [`Fetch`]. The app speaks JSON to
//! `yardd` and shares no crate with it. Each read is a file of its own under `src/client/`,
//! holding its `get` and the types of the fields the app draws.
//!
//! The real client, [`Http`], gives a read [`LIMIT`] (10 seconds) to answer, and System's and Tickets' [`SLOW_LIMIT`] (30); `src/client.rs` lists
//! the reads, one `pub mod` each.

// The reads. A new read adds one line here.
pub(crate) mod auth;
pub(crate) mod direct;
pub(crate) mod edits;
pub(crate) mod files;
pub(crate) mod inbox;
pub(crate) mod machines;
pub(crate) mod nav;
pub(crate) mod needs_you;
// Nothing reachable draws a page yet.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod page;
pub(crate) mod picture;
pub(crate) mod push;
pub(crate) mod reactions;
pub(crate) mod recent;
pub(crate) mod reports;
pub(crate) mod role_placement;
pub(crate) mod roles;
pub(crate) mod rounds;
pub(crate) mod search;
pub(crate) mod sessions;
pub(crate) mod settings;
pub(crate) mod shelf;
pub(crate) mod signed;
pub(crate) mod system;
pub(crate) mod thread;
pub(crate) mod ticket;
pub(crate) mod ticket_edit;
pub(crate) mod tickets;
pub(crate) mod topics;
pub(crate) mod updating;
pub(crate) mod works;

#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::RwLock;
use std::time::Duration;

use serde::de::DeserializeOwned;

/// Every read gives up after this long.
pub(crate) const LIMIT: Duration = Duration::from_secs(10);

/// The System and Tickets reads give up after this long: the server's heavy reads were measured
/// at 9.4 s, and a cache does not help a first open (t-1178, D-1178-2).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const SLOW_LIMIT: Duration = Duration::from_secs(30);

/// An HTTP answer: its status and body (empty when the body could not be read).
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub(crate) status: u16,
    pub(crate) body: String,
}

/// No answer came: no route, refused, a failed TLS handshake, or [`LIMIT`] passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoAnswer;

/// An HTTP answer whose body is bytes: a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Bytes {
    pub(crate) status: u16,
    pub(crate) body: Vec<u8>,
}

/// How a write is sent: `Post` and `Delete` carry bytes (a picture), `Json` is a `POST` of JSON,
/// as every topic write is (console-api.md, Writes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Post,
    Delete,
    /// `POST` with a JSON body, as the console's thread writes take it.
    Json,
}

/// The seam every read and write goes through. [`Http`] in the app; a fake in tests.
pub trait Fetch: Send + Sync {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer>;

    /// As `get`, for a read the server is slow to answer: [`SLOW_LIMIT`] in place of [`LIMIT`].
    fn get_slow(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.get(url)
    }

    /// `GET <url>` as the signed-in owner, for a ticket's sessions. [`Http`] sends the session
    /// token of `url`'s origin with every read, so it goes as `get` does; it is apart because
    /// the screens that make it say "Sign in" themselves where a plain read's 401 opens the
    /// sign-in sheet (`ui::signin::read_refused`).
    fn get_session(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.get(url)
    }

    /// `GET <url>` for its bytes. A console that serves none never answers: the test consoles
    /// that only serve the JSON reads.
    fn get_bytes(&self, _url: &str) -> Result<Bytes, NoAnswer> {
        Err(NoAnswer)
    }

    /// Sends `body` with `method`, as `application/json` for [`Method::Json`] and
    /// `application/octet-stream` otherwise, and reads the JSON answer.
    fn send(&self, method: Method, url: &str, body: &[u8]) -> Result<Answer, NoAnswer> {
        self.send_with(method, url, body, &[])
    }

    /// As [`Fetch::send`], with `headers` added: a signed write's challenge or assertion, and the
    /// `Origin` of a sign-in. A console that takes no writes never answers.
    fn send_with(
        &self,
        _method: Method,
        _url: &str,
        _body: &[u8],
        _headers: &[(&str, &str)],
    ) -> Result<Answer, NoAnswer> {
        Err(NoAnswer)
    }

    /// Waits before resending a write explicitly refused during an update. The app's
    /// updating client supplies the bounded pause and status line; other clients do not retry.
    /// `attempt` starts at zero. False stops waiting, for example when the app closes.
    fn wait_updating(&self, _attempt: u32) -> bool {
        false
    }

    /// Sets the session token of the console at `origin`, sent as `Authorization: Bearer` on the
    /// requests to that origin that need a signed-in session, and to no other; drops it with
    /// `None`. An empty one is none.
    fn set_token(&self, _origin: &str, _token: Option<String>) {}

    /// `POST <url>` with `body` as bytes and `name`, already percent-encoded, in
    /// `X-Yard-File-Name`, and reads the JSON answer. `sent` is told the bytes sent so far.
    fn upload(
        &self,
        _url: &str,
        _name: &str,
        _body: &[u8],
        _sent: &(dyn Fn(u64) + Sync),
    ) -> Result<Answer, NoAnswer> {
        Err(NoAnswer)
    }

    /// `POST` of JSON carrying a one-use challenge in `X-Yard-Challenge`, as every action
    /// button's write does (console-api.md, Each signed write). The challenge is the `id`
    /// `POST /auth/challenge` gave for this very request.
    fn send_signed(&self, _url: &str, _body: &[u8], _challenge: &str) -> Result<Answer, NoAnswer> {
        Err(NoAnswer)
    }
}

/// How long an upload may take: a file is at most 10 MB, where a write is a few bytes.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const UPLOAD_LIMIT: Duration = Duration::from_secs(300);

#[cfg(not(target_arch = "wasm32"))]
/// Reads `body` and tells `sent` how far it has got.
struct Counted<'a> {
    body: &'a [u8],
    at: usize,
    sent: &'a (dyn Fn(u64) + Sync),
}

#[cfg(not(target_arch = "wasm32"))]
impl std::io::Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.body.len() - self.at).min(64 * 1024);
        buf[..n].copy_from_slice(&self.body[self.at..self.at + n]);
        self.at += n;
        (self.sent)(self.at as u64);
        Ok(n)
    }
}

/// `scheme://host[:port]` of `url`: what a browser sends as `Origin` and what a session token is
/// bound to.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn origin_of(url: &str) -> &str {
    let rest = url.find("://").map_or(0, |i| i + 3);
    let end = url[rest..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| rest + i);
    &url[..end]
}

/// The real client: `GET` with a [`LIMIT`] on the whole request, and each console's session
/// token, by origin, for the requests to it that need a signed-in session.
#[cfg(not(target_arch = "wasm32"))]
pub struct Http(ureq::Agent, RwLock<HashMap<String, String>>, Duration);

#[cfg(not(target_arch = "wasm32"))]
impl Http {
    /// A client with no session: sign-in gives it one, or the one kept in the Keychain
    /// (`ui::signin`).
    pub fn new() -> Http {
        Http::unsigned()
    }

    /// `Authorization: Bearer <token>` for a request to `url`: every read under `/api/` wants a
    /// reader (console-api.md, "Every read wants a reader"), and pictures and writes a signed-in
    /// session. The token is the one of `url`'s own origin: another console's is never sent.
    /// With no token the request goes as it is and the console answers 401 `sign_in`.
    fn session<B>(&self, request: ureq::RequestBuilder<B>, url: &str) -> ureq::RequestBuilder<B> {
        match self.1.read().unwrap().get(origin_of(url)) {
            Some(token) => request.header("Authorization", format!("Bearer {token}")),
            None => request,
        }
    }

    fn unsigned() -> Http {
        Http::with_limits(LIMIT, SLOW_LIMIT)
    }

    /// A client whose reads give up after `limit`, and the slow ones after `slow`.
    fn with_limits(limit: Duration, slow: Duration) -> Http {
        Http(agent_config(limit).into(), RwLock::default(), slow)
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// The agent's settings: every read gives up after `limit`.
fn agent_config(limit: Duration) -> ureq::config::Config {
    ureq::Agent::config_builder()
        .timeout_global(Some(limit))
        // The origin asked is the origin read: a redirect is an answer that is not Yard.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build()
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for Http {
    fn default() -> Self {
        Http::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Fetch for Http {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        let mut res = self
            .session(self.0.get(url), url)
            .header("Accept", "application/json")
            .call()
            .map_err(|_| NoAnswer)?;
        let status = res.status().as_u16();
        // A body that is not UTF-8, is too long or is cut short is still an answer, and not a
        // read of the nav: it comes back empty.
        let body = res.body_mut().read_to_string().unwrap_or_default();
        Ok(Answer { status, body })
    }

    fn get_slow(&self, url: &str) -> Result<Answer, NoAnswer> {
        answer(
            self.session(self.0.get(url), url)
                .config()
                .timeout_global(Some(self.2))
                .build()
                .header("Accept", "application/json")
                .call(),
        )
    }

    fn get_session(&self, url: &str) -> Result<Answer, NoAnswer> {
        answer(
            self.session(self.0.get(url), url)
                .header("Accept", "application/json")
                .call(),
        )
    }

    fn get_bytes(&self, url: &str) -> Result<Bytes, NoAnswer> {
        let mut res = self
            .session(self.0.get(url), url)
            .call()
            .map_err(|_| NoAnswer)?;
        let status = res.status().as_u16();
        // A picture is at most 512 KB; ureq's own limit of 10 MB bounds what is read.
        let body = res.body_mut().read_to_vec().unwrap_or_default();
        Ok(Bytes { status, body })
    }

    fn set_token(&self, origin: &str, token: Option<String>) {
        let mut tokens = self.1.write().unwrap();
        match token.filter(|t| !t.is_empty()) {
            Some(token) => tokens.insert(origin.to_owned(), token),
            None => tokens.remove(origin),
        };
    }

    fn send_with(
        &self,
        method: Method,
        url: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> Result<Answer, NoAnswer> {
        const KIND: &str = "application/octet-stream";
        let sent = match method {
            Method::Post | Method::Json => add(self.session(self.0.post(url), url), url, headers)
                .header(
                    "Content-Type",
                    match method {
                        Method::Json => "application/json",
                        _ => KIND,
                    },
                )
                .send(body),
            // A reaction's removal carries its emoji; a picture's carries nothing.
            Method::Delete if !body.is_empty() => {
                add(self.session(self.0.delete(url), url), url, headers)
                    .header("Content-Type", "application/json")
                    .force_send_body()
                    .send(body)
            }
            Method::Delete => add(self.session(self.0.delete(url), url), url, headers)
                .header("Content-Type", KIND)
                .call(),
        };
        answer(sent)
    }

    fn send_signed(&self, url: &str, body: &[u8], challenge: &str) -> Result<Answer, NoAnswer> {
        self.send_with(Method::Json, url, body, &[("X-Yard-Challenge", challenge)])
    }

    fn upload(
        &self,
        url: &str,
        name: &str,
        body: &[u8],
        sent: &(dyn Fn(u64) + Sync),
    ) -> Result<Answer, NoAnswer> {
        let mut reader = Counted { body, at: 0, sent };
        let mut res = add(self.session(self.0.post(url), url), url, &[])
            .config()
            .timeout_global(Some(UPLOAD_LIMIT))
            .build()
            .header("Content-Type", "application/octet-stream")
            .header("Content-Length", body.len().to_string())
            .header("X-Yard-File-Name", name)
            .send(ureq::SendBody::from_reader(&mut reader))
            .map_err(|_| NoAnswer)?;
        let status = res.status().as_u16();
        let body = res.body_mut().read_to_string().unwrap_or_default();
        Ok(Answer { status, body })
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// The status and body of what a write got back.
fn answer(sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Answer, NoAnswer> {
    let mut res = sent.map_err(|_| NoAnswer)?;
    let status = res.status().as_u16();
    let body = res.body_mut().read_to_string().unwrap_or_default();
    Ok(Answer { status, body })
}

#[cfg(not(target_arch = "wasm32"))]
/// `request` with `headers` and `Accept: application/json`, and the console's own `Origin` unless
/// `headers` name one: a write with no session is held to the `Origin` rule and answered 403
/// without it, before the console says `sign_in`.
fn add<B>(
    mut request: ureq::RequestBuilder<B>,
    url: &str,
    headers: &[(&str, &str)],
) -> ureq::RequestBuilder<B> {
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if !headers
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case("origin"))
    {
        request = request.header("Origin", origin_of(url));
    }
    request.header("Accept", "application/json")
}

/// Why a read failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadError {
    /// Nothing answered.
    NoAnswer,
    /// Something answered, but not with a 200 holding the read asked for.
    NotYard,
    /// Yard answered 401 `sign_in`: no credential, or an expired session. An answer, not an
    /// outage: the sign-in sheet opens for it (`ui/signin.rs`).
    SignIn,
}

/// Whether `answer` is a 401 `sign_in`: no credential, or an expired session. A 403 `forbidden`
/// is not, and asks for no sign-in.
pub(crate) fn is_sign_in(answer: &Answer) -> bool {
    answer.status == 401
        && serde_json::from_str::<serde_json::Value>(&answer.body)
            .is_ok_and(|v| v["error"] == "sign_in")
}

/// `GET <url>`, read as JSON into `T`.
pub(crate) fn read<T: DeserializeOwned>(fetch: &dyn Fetch, url: &str) -> Result<T, ReadError> {
    read_with(fetch.get(url), url)
}

/// As [`read`], with [`SLOW_LIMIT`] to answer.
pub(crate) fn read_slow<T: DeserializeOwned>(fetch: &dyn Fetch, url: &str) -> Result<T, ReadError> {
    read_with(fetch.get_slow(url), url)
}

fn read_with<T: DeserializeOwned>(
    answer: Result<Answer, NoAnswer>,
    url: &str,
) -> Result<T, ReadError> {
    let answer = answer.map_err(|NoAnswer| ReadError::NoAnswer)?;
    if is_sign_in(&answer) {
        return Err(ReadError::SignIn);
    }
    if answer.status != 200 {
        return Err(ReadError::NotYard);
    }
    // A body that does not decode is said, with serde's reason, so a field the app does not
    // know yet shows in the log rather than as a screen gone quiet (t-1155).
    decode(url, &answer.body).map_err(|line| {
        eprintln!("{line}");
        ReadError::NotYard
    })
}

/// `body` read as a `T`; the log line of a body at `url` that does not decode, with its path and
/// serde's reason, otherwise.
fn decode<T: serde::de::DeserializeOwned>(url: &str, body: &str) -> Result<T, String> {
    serde_json::from_str(body)
        .map_err(|e| format!("yard-app: {} did not decode: {e}", path_of(url)))
}

/// The path of `url`, without its origin or query: what a log line names, so no host goes in it.
fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = rest.find('/').map_or("/", |i| &rest[i..]);
    path.split('?').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Fake};

    /// Records which kind of read each URL got.
    struct Kinds(std::sync::Mutex<Vec<(String, bool)>>);

    impl Fetch for Kinds {
        fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
            self.0.lock().unwrap().push((url.to_owned(), false));
            Err(NoAnswer)
        }
        fn get_slow(&self, url: &str) -> Result<Answer, NoAnswer> {
            self.0.lock().unwrap().push((url.to_owned(), true));
            Err(NoAnswer)
        }
    }

    #[test]
    fn the_system_and_tickets_reads_get_the_slow_limit_and_others_the_short_one() {
        assert_eq!(SLOW_LIMIT, Duration::from_secs(30));
        let kinds = Kinds(Default::default());
        let _ = system::get(&kinds, "https://y");
        let _ = tickets::get(&kinds, "https://y");
        let _ = inbox::get(&kinds, "https://y");
        let seen = kinds.0.lock().unwrap().clone();
        assert_eq!(seen[0], ("https://y/api/system".to_owned(), true));
        assert_eq!(seen[1], ("https://y/api/tickets".to_owned(), true));
        assert!(!seen[2].1, "{seen:?}");
    }

    /// A local console that answers each request 400 ms after it is sent.
    fn late_console() -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/system", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                std::thread::spawn(move || {
                    let mut seen = Vec::new();
                    let mut buf = [0u8; 512];
                    while !seen.ends_with(b"\r\n\r\n") {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => seen.extend_from_slice(&buf[..n]),
                        }
                    }
                    std::thread::sleep(Duration::from_millis(400));
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    );
                });
            }
        });
        url
    }

    #[test]
    fn the_real_client_gives_a_slow_read_its_own_limit_and_an_ordinary_read_the_short_one() {
        // The ordinary limit is below the console's 400 ms and the slow one far above it: the
        // ordinary read gives up, the slow read is answered.
        let http = Http::with_limits(Duration::from_millis(100), Duration::from_secs(20));
        let url = late_console();
        assert!(
            http.get(&url).is_err(),
            "an ordinary read waited past its limit"
        );
        let answer = http.get_slow(&url).expect("the slow read gave up early");
        assert_eq!((answer.status, answer.body.as_str()), (200, "{}"));
    }

    #[test]
    fn the_app_s_client_is_built_with_the_ten_and_thirty_second_limits() {
        assert_eq!(Http::unsigned().2, SLOW_LIMIT);
        assert_eq!(
            (LIMIT, SLOW_LIMIT),
            (Duration::from_secs(10), Duration::from_secs(30))
        );
    }

    #[test]
    fn the_requests_of_the_app_s_client_carry_ten_seconds_and_a_slow_read_thirty() {
        let (http, limits) = in_process::limits();
        let _ = http.get("http://yard.test/api/home");
        let _ = http.get_slow("http://yard.test/api/system");
        let _ = http.get_session("http://yard.test/api/files");
        assert_eq!(
            *limits.lock().unwrap(),
            [Some(LIMIT), Some(SLOW_LIMIT), Some(LIMIT)],
            "ordinary, slow, ordinary"
        );
    }

    #[test]
    fn a_log_line_names_the_path_of_a_read_and_no_host() {
        assert_eq!(path_of("http://box.example:7070/api/nav?x=1"), "/api/nav");
        assert_eq!(path_of("https://h/api/topics/8918"), "/api/topics/8918");
        assert_eq!(path_of("https://h"), "/");
    }

    #[test]
    fn a_body_that_does_not_decode_logs_its_path_and_the_reason() {
        #[derive(Debug, serde::Deserialize)]
        struct Need {
            #[allow(dead_code)]
            roles: u8,
        }
        let line = decode::<Need>("http://box.example:7070/api/nav?x=1", "{}").unwrap_err();
        assert!(
            line.starts_with("yard-app: /api/nav did not decode: "),
            "{line}"
        );
        assert!(line.contains("missing field `roles`") && !line.contains("box.example"));
        assert!(decode::<Need>("http://h/api/nav", r#"{"roles":3}"#).is_ok());
    }

    const ORIGIN: &str = "https://yard.example.ts.net";

    /// Where the test servers listen: the IPv6 loopback, so that no server can take a port
    /// a test holds closed on 127.0.0.1 (`a_closed_port_is_no_answer`) between its release
    /// and the request to it.
    const SERVE_ON: &str = "[::1]:0";

    /// A server on this machine that gives every connection `response`, byte for byte, and
    /// closes it. Returns its origin.
    fn serve(response: Vec<u8>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(SERVE_ON).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut conn in listener.incoming().flatten() {
                let mut buf = [0; 4096];
                let _ = conn.read(&mut buf);
                let _ = conn.write_all(&response);
            }
        });
        origin
    }

    /// As [`serve`], and sends each request's head down the channel.
    fn serve_heads(response: Vec<u8>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(SERVE_ON).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for mut conn in listener.incoming().flatten() {
                let mut buf = [0; 4096];
                let n = conn.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = conn.write_all(&response);
            }
        });
        (origin, rx)
    }

    fn json_200(body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    #[test]
    fn a_json_write_says_so_and_carries_the_session_token() {
        let (origin, heads) = serve_heads(json_200("{}"));
        let http = Http::unsigned();
        http.set_token(&origin, Some("tok123".into()));
        let _ = http.send(Method::Json, &format!("{origin}/api/topics/1/reply"), b"{}");
        let head = heads.recv().unwrap().to_ascii_lowercase();
        assert!(head.starts_with("post /api/topics/1/reply "), "{head}");
        assert!(
            head.contains("content-type: application/json\r\n"),
            "{head}"
        );
        assert!(head.contains("authorization: bearer tok123\r\n"), "{head}");
    }

    /// An agent whose connections never leave the process: each one keeps what is written to it
    /// and, once a whole request (its head and `Content-Length` bytes) is in, answers with
    /// `response`.
    mod in_process {
        use std::sync::{Arc, Mutex};
        use ureq::unversioned::resolver::{ArrayVec, ResolvedSocketAddrs, Resolver};
        use ureq::unversioned::transport::{
            Buffers, ConnectionDetails, Connector, LazyBuffers, NextTimeout, Transport,
        };

        type Seen = Arc<Mutex<Vec<u8>>>;

        #[derive(Debug)]
        struct Lookup;

        impl Resolver for Lookup {
            fn resolve(
                &self,
                _: &ureq::http::Uri,
                _: &ureq::config::Config,
                _: NextTimeout,
            ) -> Result<ResolvedSocketAddrs, ureq::Error> {
                let mut one = ArrayVec::from_fn(|_| "0.0.0.0:1".parse().unwrap());
                one.push("10.0.0.1:80".parse().unwrap());
                Ok(one)
            }
        }

        #[derive(Debug)]
        struct Wire {
            seen: Seen,
            response: Vec<u8>,
            buffers: LazyBuffers,
            answered: bool,
        }

        #[derive(Debug)]
        struct Pipe(Seen, Vec<u8>);

        impl Connector for Pipe {
            type Out = Wire;

            fn connect(
                &self,
                d: &ConnectionDetails,
                _: Option<()>,
            ) -> Result<Option<Wire>, ureq::Error> {
                Ok(Some(Wire {
                    seen: self.0.clone(),
                    response: self.1.clone(),
                    buffers: LazyBuffers::new(
                        d.config.input_buffer_size(),
                        d.config.output_buffer_size(),
                    ),
                    answered: false,
                }))
            }
        }

        fn whole(seen: &[u8]) -> bool {
            let text = String::from_utf8_lossy(seen).to_ascii_lowercase();
            let Some(head) = text.find("\r\n\r\n") else {
                return false;
            };
            let length = text[..head]
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .and_then(|n| n.trim().parse::<usize>().ok())
                .unwrap_or(0);
            seen.len() >= head + 4 + length
        }

        impl Transport for Wire {
            fn buffers(&mut self) -> &mut dyn Buffers {
                &mut self.buffers
            }

            fn transmit_output(
                &mut self,
                amount: usize,
                _: NextTimeout,
            ) -> Result<(), ureq::Error> {
                let out = self.buffers.output()[..amount].to_vec();
                self.seen.lock().unwrap().extend(out);
                Ok(())
            }

            fn await_input(&mut self, _: NextTimeout) -> Result<bool, ureq::Error> {
                if self.answered || !whole(&self.seen.lock().unwrap()) {
                    return Ok(false);
                }
                self.answered = true;
                let room = self.buffers.input_append_buf();
                room[..self.response.len()].copy_from_slice(&self.response);
                let n = self.response.len();
                self.buffers.input_appended(n);
                Ok(true)
            }

            fn is_open(&mut self) -> bool {
                !self.answered
            }
        }

        /// The limit each request was sent with, one per connection tried.
        pub(crate) type Limits = Arc<Mutex<Vec<Option<std::time::Duration>>>>;

        /// Notes the limit the request's own settings give, the agent's or the request's, and
        /// refuses the connection: nothing is sent and no clock runs.
        #[derive(Debug)]
        struct Probe(Limits);

        impl Connector for Probe {
            type Out = Wire;

            fn connect(
                &self,
                d: &ConnectionDetails,
                _: Option<()>,
            ) -> Result<Option<Wire>, ureq::Error> {
                self.0.lock().unwrap().push(d.config.timeouts().global);
                Err(ureq::Error::ConnectionFailed)
            }
        }

        /// The app's own client, as `Http::unsigned` builds it, over a connector that records the
        /// limit of each request.
        pub(crate) fn limits() -> (super::Http, Limits) {
            let seen = Limits::default();
            let agent = ureq::Agent::with_parts(
                super::super::agent_config(super::super::LIMIT),
                Probe(seen.clone()),
                Lookup,
            );
            (
                super::Http(
                    agent,
                    std::sync::RwLock::default(),
                    super::super::SLOW_LIMIT,
                ),
                seen,
            )
        }

        /// A client, and the bytes its requests wrote.
        pub(crate) fn http(response: Vec<u8>) -> (super::Http, Seen) {
            let seen = Seen::default();
            let config = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build();
            let agent = ureq::Agent::with_parts(config, Pipe(seen.clone(), response), Lookup);
            (
                super::Http(agent, std::sync::RwLock::default(), super::SLOW_LIMIT),
                seen,
            )
        }
    }

    #[test]
    fn an_upload_names_the_file_carries_the_token_and_counts_what_went() {
        let (http, seen) = in_process::http(json_200("{}"));
        http.set_token("http://yard.test", Some("tok123".into()));
        let went = std::sync::atomic::AtomicU64::new(0);
        let answer = http.upload("http://yard.test/api/files", "a%20b.png", b"abc", &|n| {
            went.store(n, std::sync::atomic::Ordering::Relaxed)
        });
        assert_eq!(answer.unwrap().status, 200);
        let sent = String::from_utf8(seen.lock().unwrap().clone()).unwrap();
        let head = sent.to_ascii_lowercase();
        assert!(head.starts_with("post /api/files "), "{head}");
        assert!(head.contains("x-yard-file-name: a%20b.png\r\n"), "{head}");
        assert!(head.contains("content-length: 3\r\n"), "{head}");
        assert!(head.contains("authorization: bearer tok123\r\n"), "{head}");
        assert!(
            sent.ends_with("\r\n\r\nabc"),
            "the body follows the head: {sent}"
        );
        assert_eq!(went.load(std::sync::atomic::Ordering::Relaxed), 3);
    }

    #[test]
    fn pictures_are_read_and_written_with_the_session_token() {
        let (origin, heads) = serve_heads(json_200("{}"));
        let http = Http::unsigned();
        http.set_token(&origin, Some("tok123".into()));
        let _ = http.get_bytes(&format!("{origin}/api/pictures/owner?v=ab"));
        let _ = http.send(Method::Post, &format!("{origin}/api/picture"), b"x");
        let _ = http.send(Method::Delete, &format!("{origin}/api/picture"), b"");
        for _ in 0..3 {
            let head = heads.recv().unwrap().to_ascii_lowercase();
            assert!(head.contains("authorization: bearer tok123\r\n"), "{head}");
        }
        // The JSON reads send it too: every read wants a reader. A client with no token sends
        // none.
        let _ = http.get(&format!("{origin}/api/nav"));
        let head = heads.recv().unwrap().to_ascii_lowercase();
        assert!(head.contains("authorization: bearer tok123\r\n"), "{head}");
        http.set_token(&origin, None);
        let _ = http.get_bytes(&format!("{origin}/api/pictures/owner?v=ab"));
        assert!(
            !heads
                .recv()
                .unwrap()
                .to_ascii_lowercase()
                .contains("authorization")
        );
    }

    #[test]
    fn every_read_carries_its_own_origins_token_and_no_other() {
        let (origin, heads) = serve_heads(json_200("{}"));
        let http = Http::unsigned();
        http.set_token(&origin, Some("tok123".into()));
        http.set_token("https://other.example", Some("theirs".into()));
        let _ = http.get_session(&format!("{origin}/api/tickets/38/sessions"));
        let _ = http.get(&format!("{origin}/api/inbox"));
        let _ = http.get_slow(&format!("{origin}/api/system"));
        for _ in 0..3 {
            let head = heads.recv().unwrap().to_ascii_lowercase();
            assert!(head.contains("authorization: bearer tok123\r\n"), "{head}");
            assert!(!head.contains("theirs"), "{head}");
        }
    }

    #[test]
    fn a_write_with_no_token_carries_the_consoles_own_origin() {
        let (origin, heads) = serve_heads(json_200("{}"));
        let http = Http::unsigned();
        let _ = http.send(Method::Json, &format!("{origin}/api/topics/1/reply"), b"{}");
        let _ = http.send(Method::Delete, &format!("{origin}/api/picture"), b"");
        for _ in 0..2 {
            let head = heads.recv().unwrap().to_ascii_lowercase();
            assert!(head.contains(&format!("origin: {origin}\r\n")), "{head}");
            assert!(!head.contains("authorization"), "{head}");
        }
        // An `Origin` the caller names is the one sent.
        let _ = http.send_with(
            Method::Json,
            &format!("{origin}/auth/login"),
            b"{}",
            &[("Origin", "https://named.example")],
        );
        let head = heads.recv().unwrap().to_ascii_lowercase();
        assert_eq!(head.matches("origin:").count(), 1, "{head}");
        assert!(head.contains("origin: https://named.example\r\n"), "{head}");
    }

    #[test]
    fn a_token_goes_to_its_own_origin_and_to_no_other() {
        let (a, heads_a) = serve_heads(json_200("{}"));
        let (b, heads_b) = serve_heads(json_200("{}"));
        let http = Http::unsigned();
        http.set_token(&a, Some("tok-a".into()));
        for origin in [&a, &b] {
            let _ = http.send(Method::Json, &format!("{origin}/api/topics/1/reply"), b"{}");
            let _ = http.get_bytes(&format!("{origin}/api/pictures/owner?v=ab"));
        }
        for _ in 0..2 {
            let head = heads_a.recv().unwrap().to_ascii_lowercase();
            assert!(head.contains("authorization: bearer tok-a\r\n"), "{head}");
            let head = heads_b.recv().unwrap().to_ascii_lowercase();
            assert!(!head.contains("authorization"), "{head}");
        }
        assert_eq!(
            origin_of("https://h.example:8443/api/x?y=/z"),
            "https://h.example:8443"
        );
        assert_eq!(origin_of("https://h.example?x=1"), "https://h.example");
    }

    #[test]
    fn a_redirect_is_not_followed() {
        let target = serve(json_200(fixtures::nav::NAV));
        let redirect = serve(
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {target}/api/nav\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .into_bytes(),
        );
        assert!(
            nav::get(&Http::new(), &target).is_ok(),
            "the target serves the nav"
        );
        assert_eq!(nav::get(&Http::new(), &redirect), Err(ReadError::NotYard));
    }

    #[test]
    fn a_body_that_cannot_be_read_is_an_answer_that_is_not_yard() {
        let mut not_utf8 =
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n".to_vec();
        not_utf8.extend([0xff, 0xfe, 0xfd, 0xfc]);
        let cut_short =
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{\"needs".to_vec();
        for response in [not_utf8, cut_short] {
            assert_eq!(
                nav::get(&Http::new(), &serve(response)),
                Err(ReadError::NotYard)
            );
        }
    }

    #[test]
    fn a_closed_port_is_no_answer() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let origin = format!("http://127.0.0.1:{port}");
        assert_eq!(nav::get(&Http::new(), &origin), Err(ReadError::NoAnswer));
    }

    #[test]
    fn a_closed_port_is_no_answer_while_others_serve() {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s2 = stop.clone();
        let churn = std::thread::spawn(move || {
            while !s2.load(std::sync::atomic::Ordering::Relaxed) {
                // A short-lived server: binds where the test servers bind, answers
                // whatever connects in the next few milliseconds, then closes.
                use std::io::{Read, Write};
                let listener = std::net::TcpListener::bind(SERVE_ON).unwrap();
                listener.set_nonblocking(true).unwrap();
                let until = std::time::Instant::now() + std::time::Duration::from_millis(2);
                while std::time::Instant::now() < until {
                    if let Ok((mut conn, _)) = listener.accept() {
                        let _ = conn.set_nonblocking(false);
                        let mut buf = [0; 4096];
                        let _ = conn.read(&mut buf);
                        let _ = conn.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}");
                    }
                }
            }
        });
        let mut wrong = 0;
        for _ in 0..2000 {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let origin = format!("http://127.0.0.1:{port}");
            if nav::get(&Http::new(), &origin) != Err(ReadError::NoAnswer) {
                wrong += 1;
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = churn.join();
        assert_eq!(wrong, 0, "a closed port was answered by another server");
    }

    #[test]
    fn no_answer() {
        assert_eq!(nav::get(&Fake::silent(), ORIGIN), Err(ReadError::NoAnswer));
    }

    #[test]
    fn an_answer_that_is_not_the_nav_read() {
        for (status, body) in [
            (404, "{}"),
            (200, "<html>hello</html>"),
            (200, "{\"ok\": true}"),
            (500, fixtures::nav::NAV),
        ] {
            let fake = Fake::answering(status, body);
            assert_eq!(
                nav::get(&fake, ORIGIN),
                Err(ReadError::NotYard),
                "{status} {body}"
            );
        }
    }
}
