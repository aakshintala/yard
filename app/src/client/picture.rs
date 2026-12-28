//! Pictures (console-api.md, Amendment 2026-12-05 (6)): `GET /api/pictures/{name}?v=<hash>`, with
//! `small=1` for a role's close-up, and
//! the owner's own set by `POST /api/picture` and cleared by `DELETE /api/picture`.

use serde::Deserialize;

use super::{Fetch, Method, NoAnswer, ReadError};

/// Whether `hash` is a content hash as `yardd` gives it: hex, so it is safe as a file name and
/// in an address.
pub(crate) fn is_hash(hash: &str) -> bool {
    (1..=128).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `name` as one segment of a path: the names posts carry are plain words, and anything else
/// is escaped.
fn segment(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `GET <origin>/api/pictures/<name>?v=<hash>`: the picture's bytes, or with `small` its
/// close-up's.
pub(crate) fn get(
    fetch: &dyn Fetch,
    origin: &str,
    name: &str,
    hash: &str,
    small: bool,
) -> Result<Vec<u8>, ReadError> {
    let which = if small { "small=1&" } else { "" };
    let url = format!("{origin}/api/pictures/{}?{which}v={hash}", segment(name));
    let answer = fetch
        .get_bytes(&url)
        .map_err(|NoAnswer| ReadError::NoAnswer)?;
    if answer.status != 200 || answer.body.is_empty() {
        return Err(ReadError::NotYard);
    }
    Ok(answer.body)
}

/// Why a write was not done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WriteError {
    /// Nothing answered.
    NoAnswer,
    /// The console asks the owner to sign in first.
    SignIn,
    /// The console refused it, with its reason.
    Refused(String),
}

impl WriteError {
    /// The line the owner reads.
    pub(crate) fn line(&self) -> String {
        match self {
            WriteError::NoAnswer => "Not sent: Yard did not answer".into(),
            WriteError::SignIn => "Not sent: sign in to Yard first".into(),
            WriteError::Refused(why) => format!("Not sent: {why}"),
        }
    }
}

#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    picture: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    detail: Option<String>,
}

/// What a write did: the console's own words, and the owner's picture's hash after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Written {
    pub(crate) text: String,
    pub(crate) picture: Option<String>,
}

/// A write and its answer, read as every console write answers: `ok` and `text`, or `error`.
pub(crate) fn write(
    fetch: &dyn Fetch,
    method: Method,
    url: &str,
    body: &[u8],
) -> Result<Written, WriteError> {
    write_with(fetch, method, url, body, &[])
}

/// As [`write`], with `headers` added: a signed write's challenge or assertion.
pub(crate) fn write_with(
    fetch: &dyn Fetch,
    method: Method,
    url: &str,
    body: &[u8],
    headers: &[(&str, &str)],
) -> Result<Written, WriteError> {
    let answer = fetch
        .send_with(method, url, body, headers)
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    read_reply(answer)
}

/// What a write's answer says: `ok`, or the reason it was refused.
pub(crate) fn read_reply(answer: super::Answer) -> Result<Written, WriteError> {
    let reply: Option<Reply> = serde_json::from_str(&answer.body).ok();
    // Only 401 `sign_in` asks for a sign-in: `assertion_required` and `challenge_required` are
    // 401 too, and signing in again does not answer them.
    if answer.status == 401
        && reply
            .as_ref()
            .is_some_and(|r| r.error.as_deref() == Some("sign_in"))
    {
        return Err(WriteError::SignIn);
    }
    match reply {
        Some(r) if answer.status == 200 && r.ok => Ok(Written {
            text: r.text.unwrap_or_default(),
            picture: r.picture.filter(|h| is_hash(h)),
        }),
        Some(r) => {
            Err(WriteError::Refused(r.detail.or(r.error).unwrap_or_else(
                || format!("Yard answered {}", answer.status),
            )))
        }
        None => Err(WriteError::Refused(format!(
            "Yard answered {}",
            answer.status
        ))),
    }
}

/// `POST <origin>/api/picture` with the picture's bytes.
pub(crate) fn set(fetch: &dyn Fetch, origin: &str, bytes: &[u8]) -> Result<Written, WriteError> {
    write(fetch, Method::Post, &format!("{origin}/api/picture"), bytes)
}

/// `DELETE <origin>/api/picture`.
pub(crate) fn clear(fetch: &dyn Fetch, origin: &str) -> Result<Written, WriteError> {
    write(fetch, Method::Delete, &format!("{origin}/api/picture"), &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";
    const HASH: &str = "ab12";

    #[test]
    fn a_picture_is_asked_for_by_name_and_hash() {
        let fake = Fake::console();
        fake.picture("surveyor", HASH, b"bytes");
        assert_eq!(
            get(&fake, ORIGIN, "surveyor", HASH, false).unwrap(),
            b"bytes"
        );
        assert_eq!(
            fake.asked(),
            [format!("{ORIGIN}/api/pictures/surveyor?v={HASH}")]
        );
        assert_eq!(
            get(&fake, ORIGIN, "flywheel", HASH, false),
            Err(ReadError::NotYard),
            "a name with no picture is 404"
        );
        assert_eq!(
            get(&Fake::silent(), ORIGIN, "surveyor", HASH, false),
            Err(ReadError::NoAnswer)
        );
    }

    #[test]
    fn a_name_is_one_segment_of_the_path() {
        assert_eq!(segment("design"), "design");
        assert_eq!(segment("../a b"), "..%2Fa%20b");
    }

    #[test]
    fn only_hex_is_a_hash() {
        assert!(is_hash("0123abcdef"));
        for bad in ["", "../x", "ab/cd", "zz", &"a".repeat(129)] {
            assert!(!is_hash(bad), "{bad}");
        }
    }

    #[test]
    fn set_sends_the_bytes_and_reads_the_new_hash() {
        let fake = Fake::console();
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"Your picture is set","picture":"beef"}"#,
        );
        let done = set(&fake, ORIGIN, b"jpeg").unwrap();
        assert_eq!(
            done,
            Written {
                text: "Your picture is set".into(),
                picture: Some("beef".into()),
            }
        );
        assert_eq!(
            fake.written(),
            [(
                Method::Post,
                format!("{ORIGIN}/api/picture"),
                b"jpeg".to_vec()
            )]
        );
    }

    #[test]
    fn clear_sends_a_delete() {
        let fake = Fake::console();
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"Your picture is cleared","picture":null}"#,
        );
        assert_eq!(clear(&fake, ORIGIN).unwrap().picture, None);
        assert_eq!(
            fake.written(),
            [(Method::Delete, format!("{ORIGIN}/api/picture"), Vec::new())]
        );
    }

    #[test]
    fn a_refusal_carries_its_reason() {
        let fake = Fake::console();
        fake.answer_writes(
            400,
            r#"{"ok":false,"error":"dimensions","detail":"a picture must be 64 to 1024 pixels a side"}"#,
        );
        assert_eq!(
            set(&fake, ORIGIN, b"x").unwrap_err().line(),
            "Not sent: a picture must be 64 to 1024 pixels a side"
        );
        fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
        assert_eq!(set(&fake, ORIGIN, b"x"), Err(WriteError::SignIn));
        // The other 401s are refusals, not a request to sign in.
        for code in ["assertion_required", "challenge_required"] {
            fake.answer_writes(
                401,
                &format!(r#"{{"ok":false,"error":"{code}","detail":"this needs your passkey"}}"#),
            );
            assert_eq!(
                set(&fake, ORIGIN, b"x"),
                Err(WriteError::Refused("this needs your passkey".into())),
                "{code}"
            );
        }
        fake.answer_writes(401, "<html>");
        assert_eq!(
            set(&fake, ORIGIN, b"x"),
            Err(WriteError::Refused("Yard answered 401".into()))
        );
        fake.answer_writes(502, "<html>");
        assert_eq!(
            clear(&fake, ORIGIN),
            Err(WriteError::Refused("Yard answered 502".into()))
        );
        assert_eq!(clear(&Fake::silent(), ORIGIN), Err(WriteError::NoAnswer));
    }
}
