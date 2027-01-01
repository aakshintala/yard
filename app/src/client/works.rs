//! `POST /api/works`: open a channel (console-api.md, Write endpoints), as the console's New
//! channel does. The app sends no keeper, so both writes are session writes and ask for no
//! passkey. The console checks every field and names what it refuses; the app sends what was
//! typed and shows that reason.
//!
//! And `POST /api/works/{slug}`, which edits one: only what changed is sent.

use serde_json::{Map, Value, json};

use super::nav;
use super::picture::{WriteError, read_reply};
use super::{Fetch, Method, NoAnswer};

/// A channel the console opened: its slug, and the console's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Opened {
    pub(crate) slug: String,
    pub(crate) text: String,
    /// An earlier send had already made it, with what that one sent ([`open`]).
    pub(crate) found: bool,
}

/// The slug the console makes from `name`: lower case, runs of other characters to `-`. Used only
/// when an answer leaves its `slug` out.
pub(crate) fn slug_of(name: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_owned()
}

/// Opens the channel `name` holding `scope`. `again` marks a send made after one that got no
/// answer: a 409 slug conflict then means the first send made the channel, so it is an `Opened`
/// with the console's slug, not a refusal (D-309-1).
pub(crate) fn open(
    fetch: &dyn Fetch,
    origin: &str,
    name: &str,
    scope: &str,
    answers: Option<&str>,
    again: bool,
) -> Result<Opened, WriteError> {
    let path = "/api/works";
    let mut body = json!({ "name": name, "scope": scope });
    if let Some(answers) = answers {
        body["answers"] = json!(answers);
    }
    let body = body.to_string();
    let answer = fetch
        .send_with(
            Method::Json,
            &format!("{origin}{path}"),
            body.as_bytes(),
            &[],
        )
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    let slug = serde_json::from_str::<Value>(&answer.body)
        .ok()
        .and_then(|v| v["slug"].as_str().map(str::to_owned))
        .unwrap_or_else(|| slug_of(name));
    if again && answer.status == 409 {
        return Ok(Opened {
            slug,
            text: String::new(),
            found: true,
        });
    }
    let written = read_reply(answer)?;
    Ok(Opened {
        slug,
        text: written.text,
        found: false,
    })
}

/// What an edit changes: a field left `None` stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) name: Option<String>,
    pub(crate) scope: Option<String>,
    /// Outer None leaves it alone; Some(None) clears it.
    pub(crate) answers: Option<Option<String>>,
}

impl Change {
    fn body(&self) -> String {
        let mut body = Map::new();
        if let Some(name) = &self.name {
            body.insert("name".into(), json!(name));
        }
        if let Some(scope) = &self.scope {
            body.insert("scope".into(), json!(scope));
        }
        if let Some(answers) = &self.answers {
            body.insert("answers".into(), json!(answers));
        }
        Value::Object(body).to_string()
    }

    /// Writes the change into the nav's row of the channel.
    pub(crate) fn apply(&self, work: &mut nav::Work) {
        if let Some(name) = &self.name {
            work.name.clone_from(name);
        }
        if let Some(scope) = &self.scope {
            work.scope.clone_from(scope);
        }
        if let Some(answers) = &self.answers {
            work.answers.clone_from(answers);
        }
    }

    /// Whether the channel the nav gives already holds all of the change.
    pub(crate) fn is_in(&self, work: &nav::Work) -> bool {
        self.name.as_ref().is_none_or(|n| *n == work.name)
            && self.scope.as_ref().is_none_or(|s| *s == work.scope)
            && self.answers.as_ref().is_none_or(|a| *a == work.answers)
    }
}

/// Changes the channel `slug` (`POST /api/works/{slug}`), a session write.
pub(crate) fn edit(
    fetch: &dyn Fetch,
    origin: &str,
    slug: &str,
    change: &Change,
) -> Result<(), WriteError> {
    let path = format!("/api/works/{slug}");
    let answer = fetch
        .send_with(
            Method::Json,
            &format!("{origin}{path}"),
            change.body().as_bytes(),
            &[],
        )
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    read_reply(answer).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://y";

    #[test]
    fn a_channel_is_a_session_write_with_no_keeper_and_reads_its_slug() {
        let fake = Fake::console();
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"Channel Release 2 opened","slug":"release-2"}"#,
        );
        let opened = open(
            &fake,
            ORIGIN,
            "Release 2",
            "Notes.",
            Some("flywheel"),
            false,
        )
        .unwrap();
        assert_eq!(
            opened,
            Opened {
                slug: "release-2".into(),
                text: "Channel Release 2 opened".into(),
                found: false,
            }
        );
        assert!(
            fake.challenges().is_empty(),
            "no challenge for a session write"
        );
        let written = fake.written();
        assert_eq!(written[0].1, "https://y/api/works");
        let sent: Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(
            sent,
            json!({"name": "Release 2", "scope": "Notes.", "answers": "flywheel"})
        );
    }

    #[test]
    fn a_refusal_carries_the_consoles_words() {
        let fake = Fake::console();
        fake.answer_writes(
            409,
            r#"{"ok":false,"error":"slug eval is taken: a channel has it"}"#,
        );
        let e = open(&fake, ORIGIN, "Eval", "x", None, false).unwrap_err();
        assert_eq!(
            e,
            WriteError::Refused("slug eval is taken: a channel has it".into())
        );
    }

    #[test]
    fn edits_distinguish_unchanged_cleared_and_set_answering_roles() {
        let unchanged = Change::default();
        assert_eq!(
            serde_json::from_str::<Value>(&unchanged.body()).unwrap(),
            json!({})
        );
        let cleared = Change {
            answers: Some(None),
            ..Change::default()
        };
        assert_eq!(
            serde_json::from_str::<Value>(&cleared.body()).unwrap(),
            json!({"answers": null})
        );
        let set = Change {
            answers: Some(Some("flywheel".into())),
            ..Change::default()
        };
        assert_eq!(
            serde_json::from_str::<Value>(&set.body()).unwrap(),
            json!({"answers": "flywheel"})
        );
    }

    #[test]
    fn the_slug_is_made_as_the_console_makes_it() {
        assert_eq!(slug_of("  Release 2: notes! "), "release-2-notes");
    }
}
