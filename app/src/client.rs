//! Reads from the console (`console-api.md`), behind one seam: [`Fetch`]. The app speaks JSON to
//! `yardd` and shares no crate with it. Each read is a file of its own under `src/client/`,
//! holding its `get` and the types of the fields the app draws.

// The reads. A new read adds one line here.
pub mod auth;
pub mod direct;
pub mod nav;
pub mod needs_you;
pub mod picture;
pub mod system;
pub mod thread;
pub mod topics;

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::Duration;

use serde::de::DeserializeOwned;

/// Every read gives up after this long.
pub const LIMIT: Duration = Duration::from_secs(10);

/// An HTTP answer: its status and body (empty when the body could not be read).
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub body: String,
}

/// No answer came: no route, refused, a failed TLS handshake, or [`LIMIT`] passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoAnswer;

/// An HTTP answer whose body is bytes: a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Bytes {
    pub status: u16,
    pub body: Vec<u8>,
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

    /// Sets the session token of the console at `origin`, sent as `Authorization: Bearer` on the
    /// requests to that origin that need a signed-in session, and to no other; drops it with
    /// `None`. An empty one is none.
    fn set_token(&self, _origin: &str, _token: Option<String>) {}
}

/// `scheme://host[:port]` of `url`: what a browser sends as `Origin` and what a session token is
/// bound to.
pub(crate) fn origin_of(url: &str) -> &str {
    let rest = url.find("://").map_or(0, |i| i + 3);
    let end = url[rest..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| rest + i);
    &url[..end]
}

/// The real client: `GET` with a [`LIMIT`] on the whole request, and each console's session
/// token, by origin, for the requests to it that need a signed-in session.
pub struct Http(ureq::Agent, RwLock<HashMap<String, String>>);

impl Http {
    /// A client with no session: sign-in gives it one, or the one kept in the Keychain
    /// (`ui::signin`).
    pub fn new() -> Http {
        Http::unsigned()
    }

    /// `Authorization: Bearer <token>` for a request to `url` that needs a signed-in session:
    /// pictures are served to one only, and written by one. The token is the one of `url`'s own
    /// origin: another console's is never sent. With no token the request goes as it is and the
    /// console answers 401. The JSON reads send none: an expired token would refuse them.
    fn session<B>(&self, request: ureq::RequestBuilder<B>, url: &str) -> ureq::RequestBuilder<B> {
        match self.1.read().unwrap().get(origin_of(url)) {
            Some(token) => request.header("Authorization", format!("Bearer {token}")),
            None => request,
        }
    }

    fn unsigned() -> Http {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(LIMIT))
            // The origin asked is the origin read: a redirect is an answer that is not Yard.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .build();
        Http(config.into(), RwLock::default())
    }
}

impl Default for Http {
    fn default() -> Self {
        Http::new()
    }
}

impl Fetch for Http {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        let mut res = self
            .0
            .get(url)
            .header("Accept", "application/json")
            .call()
            .map_err(|_| NoAnswer)?;
        let status = res.status().as_u16();
        // A body that is not UTF-8, is too long or is cut short is still an answer, and not a
        // read of the nav: it comes back empty.
        let body = res.body_mut().read_to_string().unwrap_or_default();
        Ok(Answer { status, body })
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
            Method::Delete => add(self.session(self.0.delete(url), url), url, headers)
                .header("Content-Type", KIND)
                .call(),
        };
        let mut res = sent.map_err(|_| NoAnswer)?;
        let status = res.status().as_u16();
        let body = res.body_mut().read_to_string().unwrap_or_default();
        Ok(Answer { status, body })
    }
}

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
pub enum ReadError {
    /// Nothing answered.
    NoAnswer,
    /// Something answered, but not with a 200 holding the read asked for.
    NotYard,
}

/// `GET <url>`, read as JSON into `T`.
pub(crate) fn read<T: DeserializeOwned>(fetch: &dyn Fetch, url: &str) -> Result<T, ReadError> {
    let answer = fetch.get(url).map_err(|NoAnswer| ReadError::NoAnswer)?;
    if answer.status != 200 {
        return Err(ReadError::NotYard);
    }
    serde_json::from_str(&answer.body).map_err(|_| ReadError::NotYard)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Fake};

    const ORIGIN: &str = "https://yard.example.ts.net";

    /// A server on this machine that gives every connection `response`, byte for byte, and
    /// closes it. Returns its origin.
    fn serve(response: Vec<u8>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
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
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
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
        // The JSON reads send none, and neither does a client with no token.
        let _ = http.get(&format!("{origin}/api/nav"));
        assert!(
            !heads
                .recv()
                .unwrap()
                .to_ascii_lowercase()
                .contains("authorization")
        );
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
