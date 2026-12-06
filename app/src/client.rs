//! Reads from the console (`console-api.md`), behind one seam: [`Fetch`]. The app speaks JSON to
//! `yardd` and shares no crate with it; the types here hold the fields the app draws.

use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Every read gives up after this long.
pub const LIMIT: Duration = Duration::from_secs(10);

/// An HTTP answer: its status and body.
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
        let body = res.body_mut().read_to_string().map_err(|_| NoAnswer)?;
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
