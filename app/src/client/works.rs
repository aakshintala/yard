//! `POST /api/works`: open a channel (console-api.md, Write endpoints), as the console's New
//! channel does. With no keeper it is a session write; with a keeper it is an action write and
//! goes signed (console-api.md, Each signed write). The console checks every field and names
//! what it refuses; the app sends what was typed and shows that reason.
//!
//! And `POST /api/works/{slug}`, which edits one: only what changed is sent, and it is signed
//! when the keeper is among it.

use serde_json::{Map, Value, json};

use super::auth;
use super::nav;
use super::picture::{WriteError, read_reply};
use super::{Fetch, Method, NoAnswer};
use crate::platform::Passkey as Signer;

/// A channel the console opened: its slug, and the console's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Opened {
    pub(crate) slug: String,
    pub(crate) text: String,
    /// An earlier send had already made it, with what that one sent ([`open_again`]).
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

/// [`open_again`] for a first send.
#[cfg(test)]
pub(crate) fn open(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    name: &str,
    scope: &str,
    keeper: Option<&str>,
) -> Result<Opened, WriteError> {
    open_again(fetch, passkey, origin, name, scope, keeper, false)
}

/// Opens the channel `name` holding `scope`, kept by `keeper` when there is one. With
/// `unanswered`, sent again after a send that got no answer: a 409 slug conflict then means the
/// first send made the channel, so it is an `Opened` with the console's slug, not a refusal (D-309-1).
pub(crate) fn open_again(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    name: &str,
    scope: &str,
    keeper: Option<&str>,
    again: bool,
) -> Result<Opened, WriteError> {
    let path = "/api/works";
    let body = match keeper {
        Some(k) => json!({ "name": name, "scope": scope, "keeper": k }),
        None => json!({ "name": name, "scope": scope }),
    }
    .to_string();
    let header = match keeper {
        Some(_) => Some(auth::one_use(fetch, passkey, origin, path, &body)?),
        None => None,
    };
    let headers: Vec<(&str, &str)> = header.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let answer = fetch
        .send_with(
            Method::Json,
            &format!("{origin}{path}"),
            body.as_bytes(),
            &headers,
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
    /// `Some(None)` removes the keeper.
    pub(crate) keeper: Option<Option<String>>,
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
        if let Some(keeper) = &self.keeper {
            body.insert("keeper".into(), json!(keeper));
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
        if let Some(keeper) = &self.keeper {
            work.keeper.clone_from(keeper);
            // The nav calls a channel with a keeper a stream (console-api.md, The nav read).
            work.kind = if keeper.is_some() { "stream" } else { "work" }.into();
        }
    }

    /// Whether the channel the nav gives already holds all of the change.
    pub(crate) fn is_in(&self, work: &nav::Work) -> bool {
        self.name.as_ref().is_none_or(|n| *n == work.name)
            && self.scope.as_ref().is_none_or(|s| *s == work.scope)
            && self.keeper.as_ref().is_none_or(|k| *k == work.keeper)
    }
}

/// What a saved edit answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Saved {
    /// The console's own words.
    pub(crate) text: String,
    /// The tickets that stay in a channel just given a keeper; 0 for any other save, and for an
    /// answer without the field.
    pub(crate) staying: u64,
}

/// Changes the channel `slug` (`POST /api/works/{slug}`).
pub(crate) fn edit(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    slug: &str,
    change: &Change,
) -> Result<Saved, WriteError> {
    let path = format!("/api/works/{slug}");
    let body = change.body();
    let header = match change.keeper {
        Some(_) => Some(auth::one_use(fetch, passkey, origin, &path, &body)?),
        None => None,
    };
    let headers: Vec<(&str, &str)> = header.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let answer = fetch
        .send_with(
            Method::Json,
            &format!("{origin}{path}"),
            body.as_bytes(),
            &headers,
        )
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    let staying = serde_json::from_str::<Value>(&answer.body)
        .ok()
        .and_then(|v| v["staying"].as_u64())
        .unwrap_or(0);
    let written = read_reply(answer)?;
    Ok(Saved {
        text: written.text,
        staying,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, Passkeys};

    const ORIGIN: &str = "https://y";

    #[test]
    fn a_channel_with_no_keeper_goes_as_a_session_write_and_reads_its_slug() {
        let fake = Fake::console();
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"Channel Release 2 opened","slug":"release-2"}"#,
        );
        let opened = open(
            &fake,
            &Passkeys::signing(),
            ORIGIN,
            "Release 2",
            "Notes.",
            None,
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
        assert_eq!(sent, json!({"name": "Release 2", "scope": "Notes."}));
    }

    #[test]
    fn a_channel_with_a_keeper_is_signed_for_the_exact_body() {
        let fake = Fake::console();
        open(
            &fake,
            &Passkeys::signing(),
            ORIGIN,
            "Flakes",
            "Flaky tests.",
            Some("surveyor"),
        )
        .unwrap();
        let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
        assert_eq!(asked["path"], "/api/works");
        let written = fake.written();
        assert_eq!(
            asked["body"],
            String::from_utf8_lossy(&written[0].2).as_ref()
        );
        let sent: Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(
            sent,
            json!({"name": "Flakes", "scope": "Flaky tests.", "keeper": "surveyor"})
        );
        assert_eq!(fake.headers()[0].1, "X-Yard-Challenge: c-1");
    }

    #[test]
    fn a_refusal_carries_the_consoles_words() {
        let fake = Fake::console();
        fake.answer_writes(
            409,
            r#"{"ok":false,"error":"slug eval is taken: a channel has it"}"#,
        );
        let e = open(&fake, &Passkeys::signing(), ORIGIN, "Eval", "x", None).unwrap_err();
        assert_eq!(
            e,
            WriteError::Refused("slug eval is taken: a channel has it".into())
        );
    }

    #[test]
    fn the_slug_is_made_as_the_console_makes_it() {
        assert_eq!(slug_of("  Release 2: notes! "), "release-2-notes");
    }
}
