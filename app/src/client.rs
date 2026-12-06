//! Reads from the console (`console-api.md`), behind one seam: [`Fetch`]. The app speaks JSON to
//! `yardd` and shares no crate with it; the types here hold the fields the app draws.

use std::time::Duration;

use serde::Deserialize;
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

/// The seam every read goes through. [`Http`] in the app; a fake in tests.
pub trait Fetch: Send + Sync {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer>;
}

/// The real client: `GET` with a [`LIMIT`] on the whole request.
pub struct Http(ureq::Agent);

impl Http {
    pub fn new() -> Http {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(LIMIT))
            // The origin asked is the origin read: a redirect is an answer that is not Yard.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .build();
        Http(config.into())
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
}

/// Why a read failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// Nothing answered.
    NoAnswer,
    /// Something answered, but not with a 200 holding the read asked for.
    NotYard,
}

fn read<T: DeserializeOwned>(fetch: &dyn Fetch, url: &str) -> Result<T, ReadError> {
    let answer = fetch.get(url).map_err(|NoAnswer| ReadError::NoAnswer)?;
    if answer.status != 200 {
        return Err(ReadError::NotYard);
    }
    serde_json::from_str(&answer.body).map_err(|_| ReadError::NotYard)
}

/// `GET <origin>/api/nav`.
pub fn nav(fetch: &dyn Fetch, origin: &str) -> Result<Nav, ReadError> {
    read(fetch, &format!("{origin}/api/nav"))
}

/// `GET <origin>/api/topics/<id>`.
pub fn thread(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<Thread, ReadError> {
    read(fetch, &format!("{origin}/api/topics/{id}"))
}

/// `GET /api/nav`: the left column.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Nav {
    pub needs_you: u32,
    pub merged_today: u32,
    pub works: Vec<Work>,
    pub general: Counts,
    pub direct: Vec<Direct>,
    pub system: System,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Work {
    pub slug: String,
    pub name: String,
    pub kind: String,
    pub open: u32,
    pub needs_you: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Counts {
    pub open: u32,
    pub needs_you: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Direct {
    pub role: String,
    pub needs_you: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct System {
    pub state: String,
}

/// `GET /api/topics/{id}`: one thread.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Thread {
    pub id: u64,
    pub title: String,
    pub state: String,
    pub posts: Vec<Post>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Post {
    pub id: u64,
    /// Milliseconds since 1970 UTC; drawn with [`crate::time::stamp`].
    pub at: i64,
    pub sender: String,
    pub kind: String,
    pub text: String,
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

    fn json_200(body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    #[test]
    fn a_redirect_is_not_followed() {
        let target = serve(json_200(fixtures::NAV));
        let redirect = serve(
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {target}/api/nav\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .into_bytes(),
        );
        assert!(
            nav(&Http::new(), &target).is_ok(),
            "the target serves the nav"
        );
        assert_eq!(nav(&Http::new(), &redirect), Err(ReadError::NotYard));
    }

    #[test]
    fn a_body_that_cannot_be_read_is_an_answer_that_is_not_yard() {
        let mut not_utf8 =
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n".to_vec();
        not_utf8.extend([0xff, 0xfe, 0xfd, 0xfc]);
        let cut_short =
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{\"needs".to_vec();
        for response in [not_utf8, cut_short] {
            assert_eq!(nav(&Http::new(), &serve(response)), Err(ReadError::NotYard));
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
        assert_eq!(nav(&Http::new(), &origin), Err(ReadError::NoAnswer));
    }

    #[test]
    fn nav_reads_the_fixture() {
        let fake = Fake::console();
        let nav = nav(&fake, ORIGIN).unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/nav"]);
        assert_eq!((nav.needs_you, nav.merged_today), (3, 31));
        assert_eq!(nav.works[0].slug, "eval");
        assert_eq!(
            nav.general,
            Counts {
                open: 2,
                needs_you: 1
            }
        );
        assert_eq!(nav.direct[0].role, "surveyor");
        assert_eq!(nav.system.state, "running");
    }

    #[test]
    fn every_thread_fixture_reads() {
        for (id, _) in fixtures::THREADS {
            let fake = Fake::console();
            let t = thread(&fake, ORIGIN, *id).unwrap();
            assert_eq!(t.id, *id);
            assert!(!t.posts.is_empty(), "thread {id} has posts");
        }
    }

    #[test]
    fn a_thread_reads_its_posts() {
        let t = thread(&Fake::console(), ORIGIN, 1).unwrap();
        assert_eq!(t.posts[0].sender, "coordinator");
        assert_eq!(t.posts[0].at, 1_796_213_400_000);
        assert_eq!(t.posts[0].kind, "question");
    }

    #[test]
    fn no_answer() {
        assert_eq!(nav(&Fake::silent(), ORIGIN), Err(ReadError::NoAnswer));
    }

    #[test]
    fn an_answer_that_is_not_the_nav_read() {
        for (status, body) in [
            (404, "{}"),
            (200, "<html>hello</html>"),
            (200, "{\"ok\": true}"),
            (500, fixtures::NAV),
        ] {
            let fake = Fake::answering(status, body);
            assert_eq!(
                nav(&fake, ORIGIN),
                Err(ReadError::NotYard),
                "{status} {body}"
            );
        }
    }
}
