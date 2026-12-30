//! `GET /api/sessions/{run}/events` and `GET /api/sessions/search`: one run of a session and its
//! events, and the events that hold some words (console-api.md, Sessions). Both want a reader,
//! so they go with the owner's token (`Fetch::get_session`) and answer 401 `sign_in` without one.

use serde::Deserialize;
use serde_json::Value;

use super::topics::escape;
use super::{Fetch, NoAnswer, ReadError};

/// Why a read gave no run or no hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failed {
    /// 401: no reader. The page offers Sign in.
    SignIn,
    /// 404: no such run.
    Missing,
    /// 403: a run the reader may not read.
    Refused,
    Read(ReadError),
}

/// What a session run's read gives: the run whole, and its events after the `n` asked.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Log {
    pub(crate) run: Run,
    #[serde(default)]
    pub(crate) events: Vec<Event>,
}

/// A run, as `runs[]` of a ticket's sessions gives it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Run {
    pub(crate) id: i64,
    #[serde(default)]
    pub(crate) ticket: Option<String>,
    #[serde(default)]
    pub(crate) role: Option<String>,
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) side: Option<String>,
    #[serde(default)]
    pub(crate) harness: Option<String>,
    #[serde(default)]
    pub(crate) model: Option<String>,
    #[serde(default)]
    pub(crate) started_at: Option<i64>,
    /// `None` while it runs: the page reads again with `after`.
    #[serde(default)]
    pub(crate) ended_at: Option<i64>,
    /// Secrets removed from its events.
    #[serde(default)]
    pub(crate) removed: u64,
    #[serde(default)]
    pub(crate) events: u64,
    /// When its events were deleted by age.
    #[serde(default)]
    pub(crate) pruned_at: Option<i64>,
    /// `done`, `failed` or `stopped`; `None` while it runs and for an activation.
    #[serde(default)]
    pub(crate) outcome: Option<String>,
    /// What its job cost, when yard has it.
    #[serde(default)]
    pub(crate) cost_usd: Option<f64>,
    /// `<owner>/<name>` of its ticket, which a bare `PR #<n>` in its messages is of.
    #[serde(default)]
    pub(crate) repo: Option<String>,
    /// Its selected and actual machines, account and state; nothing recorded for a job reader.
    #[serde(default)]
    pub(crate) machines: super::machines::Machines,
}

/// One event: `told`, `said`, `tool`, `compacted`, `usage`, `call1_usage` or `end`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Event {
    pub(crate) n: i64,
    #[serde(default)]
    pub(crate) at: Option<i64>,
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) text: String,
    #[serde(default)]
    pub(crate) meta: Value,
}

/// `GET <origin>/api/sessions/<run>/events`, with `?after=<n>` for the events after `n` only.
pub(crate) fn events(
    fetch: &dyn Fetch,
    origin: &str,
    run: i64,
    after: Option<i64>,
) -> Result<Log, Failed> {
    let mut url = format!("{origin}/api/sessions/{run}/events");
    if let Some(n) = after {
        url += &format!("?after={n}");
    }
    read(fetch, &url)
}

/// `GET <origin>/api/sessions/search?q=<words>`: the events that hold every word, newest first.
pub(crate) fn search(fetch: &dyn Fetch, origin: &str, words: &str) -> Result<Vec<Hit>, Failed> {
    let url = format!("{origin}/api/sessions/search?q={}", escape(words.trim()));
    read::<Hits>(fetch, &url).map(|h| h.hits)
}

fn read<T: serde::de::DeserializeOwned>(fetch: &dyn Fetch, url: &str) -> Result<T, Failed> {
    let answer = fetch
        .get_session(url)
        .map_err(|NoAnswer| Failed::Read(ReadError::NoAnswer))?;
    match answer.status {
        200 => serde_json::from_str(&answer.body).map_err(|_| Failed::Read(ReadError::NotYard)),
        401 => Err(Failed::SignIn),
        403 => Err(Failed::Refused),
        404 => Err(Failed::Missing),
        _ => Err(Failed::Read(ReadError::NotYard)),
    }
}

#[derive(Deserialize)]
struct Hits {
    #[serde(default)]
    hits: Vec<Hit>,
}

/// An event that holds the words.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Hit {
    pub(crate) run: i64,
    pub(crate) n: i64,
    /// The event's kind.
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) ticket: Option<String>,
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[serde(default)]
    pub(crate) role: Option<String>,
    pub(crate) at: i64,
    /// The matching text, each word found between `[` and `]`.
    #[serde(default)]
    pub(crate) snippet: String,
}

impl Hit {
    /// The snippet without its markers, and the byte ranges they held: the words found. The text
    /// may hold brackets of its own, so of the innermost pairs those that hold a word of the
    /// query are the markers; when none does, every innermost pair is.
    pub(crate) fn marked(&self, query: &[&str]) -> (String, Vec<std::ops::Range<usize>>) {
        // A `]` closes the nearest `[` before it; a bracket the text itself holds stays in the text.
        let chars: Vec<char> = self.snippet.chars().collect();
        let mut open = Vec::new();
        let mut pairs = std::collections::HashMap::new();
        for (i, c) in chars.iter().enumerate() {
            match c {
                '[' => open.push(i),
                ']' => {
                    if let Some(o) = open.pop() {
                        pairs.insert(o, i);
                    }
                }
                _ => {}
            }
        }
        // A pair that holds another is the text's own brackets around the found words.
        let all: Vec<(usize, usize)> = pairs.iter().map(|(o, c)| (*o, *c)).collect();
        pairs.retain(|o, c| !all.iter().any(|(o2, c2)| o < o2 && c2 < c));
        // The last query word matches by its start, the others whole.
        let found = |o: usize, c: usize| {
            let held: String = chars[o + 1..c].iter().collect::<String>().to_lowercase();
            held.split(|ch: char| !ch.is_alphanumeric()).any(|t| {
                !t.is_empty()
                    && query.iter().enumerate().any(|(i, w)| {
                        let w = w.to_lowercase();
                        !w.is_empty()
                            && if i + 1 == query.len() {
                                t.starts_with(&w)
                            } else {
                                t == w
                            }
                    })
            })
        };
        if pairs.iter().any(|(o, c)| found(*o, *c)) {
            pairs.retain(|o, c| found(*o, *c));
        }
        let closes: std::collections::HashSet<usize> = pairs.values().copied().collect();
        let (mut out, mut ranges, mut starts) = (String::new(), Vec::new(), Vec::new());
        for (i, c) in chars.iter().enumerate() {
            if pairs.contains_key(&i) {
                starts.push(out.len());
            } else if closes.contains(&i) {
                let start = starts.pop().unwrap_or_default();
                if start < out.len() {
                    ranges.push(start..out.len());
                }
            } else {
                out.push(*c);
            }
        }
        (out, ranges)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    #[test]
    fn every_run_fixture_reads_and_needs_the_owners_token() {
        let fake = Fake::console();
        assert_eq!(events(&fake, ORIGIN, 12, None), Err(Failed::SignIn));
        fake.set_token(ORIGIN, Some("tok".into()));
        for run in [9, 12, 14] {
            let log = events(&fake, ORIGIN, run, None).unwrap();
            assert_eq!(log.run.id, run);
            assert!(!log.events.is_empty());
        }
        let log = events(&fake, ORIGIN, 12, None).unwrap();
        assert_eq!(log.run.ticket.as_deref(), Some("t-49"));
        assert_eq!(log.run.removed, 1);
        assert_eq!(
            log.events
                .iter()
                .map(|e| e.kind.as_str())
                .collect::<Vec<_>>(),
            ["told", "said", "tool", "compacted", "usage", "end"]
        );
        assert_eq!(log.events[2].meta["left_out"], 412);
        assert_eq!(events(&fake, ORIGIN, 77, None), Err(Failed::Missing));
    }

    #[test]
    fn after_asks_only_the_newer_events() {
        let fake = Fake::console();
        fake.set_token(ORIGIN, Some("tok".into()));
        events(&fake, ORIGIN, 14, Some(3)).unwrap();
        assert_eq!(
            fake.asked().last().unwrap(),
            &format!("{ORIGIN}/api/sessions/14/events?after=3")
        );
    }

    #[test]
    fn a_snippet_with_its_own_brackets_marks_only_the_found_word() {
        let hit = |snippet: &str| Hit {
            snippet: snippet.into(),
            ..serde_json::from_str(r#"{"run":1,"n":1,"at":1}"#).unwrap()
        };
        let (text, words) = hit("see [0, [parser]] now").marked(&["parser"]);
        assert_eq!(text, "see [0, parser] now");
        assert_eq!(
            words.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(),
            ["parser"]
        );
        let (text, words) = hit("a ] b [x[y]").marked(&["y"]);
        assert_eq!((text.as_str(), words.len()), ("a ] b [xy", 1));
        let (text, words) = hit("[parserized] [parser] [fix]").marked(&["parser", "fix"]);
        assert_eq!(text, "[parserized] parser fix");
        assert_eq!(words.len(), 2);
        let (text, words) = hit("see [0] and [parser] here").marked(&["parser"]);
        assert_eq!(text, "see [0] and parser here");
        assert_eq!(
            words.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(),
            ["parser"]
        );
    }

    #[test]
    fn the_search_reads_the_hits_and_their_marked_words() {
        let fake = Fake::console();
        assert_eq!(search(&fake, ORIGIN, "parser"), Err(Failed::SignIn));
        fake.set_token(ORIGIN, Some("tok".into()));
        let hits = search(&fake, ORIGIN, "parser fix").unwrap();
        assert_eq!(
            fake.asked().last().unwrap(),
            &format!("{ORIGIN}/api/sessions/search?q=parser%20fix")
        );
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[2].role.as_deref(), Some("surveyor"));
        assert!(hits[2].ticket.is_none());
        let (text, words) = hits[0].marked(&["parser"]);
        assert_eq!(text, "The parser fix holds; checking the empty-input test.");
        assert_eq!(
            words.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(),
            ["parser"]
        );
    }

    #[test]
    fn a_refused_run_and_a_console_that_is_not_yard_say_so() {
        for (status, failed) in [
            (403, Failed::Refused),
            (500, Failed::Read(ReadError::NotYard)),
        ] {
            let fake = Fake::answering(status, "{}");
            fake.set_token(ORIGIN, Some("tok".into()));
            assert_eq!(events(&fake, ORIGIN, 12, None), Err(failed));
        }
    }
}
