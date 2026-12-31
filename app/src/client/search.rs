//! `GET /api/search`: threads and tickets that hold the typed words (console-api.md, Amendment
//! 2026-12-06 (11)).

use serde::Deserialize;
use serde_json::Value;

use super::topics::escape;
use super::{Fetch, NoAnswer, ReadError};

/// The most bytes of words the console takes in `q`, after trimming (console-api.md).
pub(crate) const LONGEST: usize = 200;

/// Why a page was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failed {
    /// The console refused `q` for its length, a 400.
    TooLong,
    /// Sessions' search wants a reader: 401 `sign_in` (console-api.md, Sessions).
    SignIn,
    Read(ReadError),
}

/// What is asked: the words and the three chips. A chip left at Any is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Query {
    pub(crate) words: String,
    /// `topic` or `ticket`; `session` asks sessions' own search instead.
    pub(crate) kind: Option<String>,
    /// A work slug, `general` or `role:<name>`.
    pub(crate) place: Option<String>,
    /// A role or `owner`.
    pub(crate) from: Option<String>,
}

impl Query {
    /// The address of the page of results after `before`, or of the first page.
    pub(crate) fn url(&self, origin: &str, before: Option<&Value>) -> String {
        let mut url = format!("{origin}/api/search?q={}", escape(self.words.trim()));
        for (name, value) in [
            ("kind", &self.kind),
            ("in", &self.place),
            ("from", &self.from),
        ] {
            if let Some(v) = value {
                url += &format!("&{name}={}", escape(v));
            }
        }
        if let Some(before) = before {
            let cursor = before
                .as_str()
                .map_or_else(|| before.to_string(), str::to_owned);
            url += &format!("&before={}", escape(&cursor));
        }
        url
    }
}

/// One page of results, 20 to a page.
pub(crate) fn get(
    fetch: &dyn Fetch,
    origin: &str,
    query: &Query,
    before: Option<&Value>,
) -> Result<Page, Failed> {
    let answer = fetch
        .get(&query.url(origin, before))
        .map_err(|NoAnswer| Failed::Read(ReadError::NoAnswer))?;
    match answer.status {
        // The app sends only the chips it lists, so the one thing left to refuse is `q`.
        400 => Err(Failed::TooLong),
        200 => serde_json::from_str(&answer.body).map_err(|_| Failed::Read(ReadError::NotYard)),
        _ => Err(Failed::Read(ReadError::NotYard)),
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Page {
    pub(crate) results: Vec<Found>,
    /// Pass as `before` for the next page; none on the last.
    #[serde(default)]
    pub(crate) next_before: Option<Value>,
}

/// A result: a thread or a ticket, or an event of a session, which sessions' own search gives.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Found {
    Topic(Topic),
    Ticket(Ticket),
    #[serde(skip)]
    Session(super::sessions::Hit),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Topic {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) place: Place,
    /// `open` or `closed`: a closed thread is drawn as Done. Search no
    /// longer sends it (threads never close), so it is empty.
    #[serde(default)]
    pub(crate) state: String,
    #[serde(default)]
    pub(crate) muted: bool,
    pub(crate) matches: u32,
    pub(crate) line: Line,
    pub(crate) last_at: i64,
    #[serde(default)]
    pub(crate) activity: Vec<super::thread::Activity>,
    #[serde(default)]
    pub(crate) role_machines: Vec<super::machines::InThread>,
    #[serde(default)]
    pub(crate) in_title: bool,
}

/// Where a thread is: a piece of work or stream, General, a role's page, or
/// `direct` for the conversation with a role itself, whose title is the role's id.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Place {
    pub(crate) kind: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) slug: Option<String>,
    #[serde(default)]
    pub(crate) hidden: bool,
}

/// The best matching post.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Line {
    pub(crate) post: u64,
    pub(crate) sender: String,
    pub(crate) text: String,
    pub(crate) at: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Ticket {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) state: String,
    /// The matching line of the body, when the title does not hold the words.
    #[serde(default)]
    pub(crate) line: Option<String>,
    pub(crate) last_at: i64,
    #[serde(default)]
    pub(crate) in_title: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    #[test]
    fn the_fixture_reads_as_two_threads_and_a_ticket() {
        let query = Query {
            words: "box".into(),
            ..Query::default()
        };
        let page = get(&Fake::console(), ORIGIN, &query, None).unwrap();
        assert_eq!(page.results.len(), 3);
        assert!(matches!(&page.results[0], Found::Topic(t) if t.id == 30 && t.matches == 4));
        assert!(matches!(&page.results[2], Found::Ticket(t) if t.id == "t-56" && t.line.is_none()));
        assert_eq!(page.next_before, None);
    }

    #[test]
    fn the_chips_and_the_cursor_go_in_the_query_escaped() {
        let query = Query {
            words: " merge queue ".into(),
            kind: Some("topic".into()),
            place: Some("role:design".into()),
            from: Some("owner".into()),
        };
        assert_eq!(
            query.url(ORIGIN, Some(&Value::from("c 1"))),
            format!(
                "{ORIGIN}/api/search?q=merge%20queue&kind=topic&in=role%3Adesign&from=owner&before=c%201"
            )
        );
        assert_eq!(
            query.url(ORIGIN, Some(&Value::from(42))),
            format!("{}&before=42", query.url(ORIGIN, None))
        );
    }
}
