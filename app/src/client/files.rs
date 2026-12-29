//! Files on a post (console-api.md, Amendment 2026-12-06 (12)): what a read lists of each,
//! `POST /api/files` to upload one, `GET /api/files/{id}` for an image's bytes,
//! `GET /api/files/{id}/text` for the text of a file the app draws itself, and the viewer's
//! address for any other kind.
//!
//! An upload goes through `Fetch::upload`.

use serde::Deserialize;

use super::picture::{self, WriteError, Written};
use super::{Fetch, Method, NoAnswer, ReadError};

/// At most this many files go on a post.
pub(crate) const MOST: usize = 10;

/// A text file over this many bytes opens in the browser, not in the app: 1 MB, as
/// `attach::size` counts it.
pub(crate) const TEXT_MOST: u64 = 1_000_000;

/// A file on a post, as `posts[].files[]` lists it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct File {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) size: u64,
    /// Only on an image.
    #[serde(default)]
    pub(crate) width: Option<u32>,
    #[serde(default)]
    pub(crate) height: Option<u32>,
    #[serde(default)]
    pub(crate) removed: bool,
    #[serde(default)]
    pub(crate) missing: bool,
}

impl File {
    /// Its width and height when it is an image drawn in the post.
    pub(crate) fn image(&self) -> Option<(u32, u32)> {
        match (self.width, self.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
            _ => None,
        }
    }

    /// Whether the app opens it on a screen of its own (app.md, Files on a post in the app).
    pub(crate) fn reads_in_app(&self) -> bool {
        matches!(self.kind.as_str(), "markdown" | "text" | "csv" | "json") && self.size <= TEXT_MOST
    }
}

/// The viewer's address for file `id`: a page from `yardd` the system's browser opens.
pub(crate) fn viewer(origin: &str, id: u64) -> String {
    format!("{origin}/files/{id}")
}

/// `GET <origin>/api/files/<id>`: the file's bytes, to a signed-in session.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<Vec<u8>, ReadError> {
    let answer = fetch
        .get_bytes(&format!("{origin}/api/files/{id}"))
        .map_err(|NoAnswer| ReadError::NoAnswer)?;
    if answer.status != 200 || answer.body.is_empty() {
        return Err(ReadError::NotYard);
    }
    Ok(answer.body)
}

#[derive(Deserialize)]
struct Text {
    text: String,
}

/// `GET <origin>/api/files/<id>/text`: what a Markdown, plain text, CSV or JSON file says. It may
/// be a megabyte, so it takes the slow limit.
pub(crate) fn text(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<String, ReadError> {
    super::read_slow::<Text>(fetch, &format!("{origin}/api/files/{id}/text")).map(|t| t.text)
}

/// `name` as `X-Yard-File-Name` carries it: UTF-8, percent-encoded.
pub(crate) fn encode(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[derive(Deserialize)]
struct Uploaded {
    id: u64,
}

#[derive(Deserialize)]
struct Refused {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    detail: Option<String>,
}

/// `POST <origin>/api/files` with the file's bytes: the id it is stored under, to put on a
/// post. `unnamed` says the owner gave it no name and `name` is the app's, as for a pasted image.
/// `sent` is told how many bytes have gone so far.
pub(crate) fn upload(
    fetch: &dyn Fetch,
    origin: &str,
    name: &str,
    unnamed: bool,
    bytes: &[u8],
    sent: &(dyn Fn(u64) + Sync),
) -> Result<u64, WriteError> {
    let query = if unnamed { "?unnamed=1" } else { "" };
    let url = format!("{origin}/api/files{query}");
    let answer = fetch
        .upload(&url, &encode(name), bytes, sent)
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    if answer.status == 401 {
        return Err(WriteError::SignIn);
    }
    if answer.status == 200
        && let Ok(up) = serde_json::from_str::<Uploaded>(&answer.body)
    {
        return Ok(up.id);
    }
    let refused: Option<Refused> = serde_json::from_str(&answer.body).ok();
    let why = refused.and_then(|r| r.detail.or(r.error));
    Err(WriteError::Refused(match (answer.status, why.as_deref()) {
        (413, _) | (_, Some("size")) => "this file is too large for Yard".into(),
        (_, Some("kind")) => "Yard does not take this kind of file".into(),
        (_, Some(why)) => why.to_owned(),
        (status, None) => format!("Yard answered {status}"),
    }))
}

/// Why a file was not taken off its post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RemoveError {
    /// The console answered 404: the file is already gone. Its reason, as the console gave it.
    Gone(String),
    /// Any other refusal, or no answer: the file stays.
    Failed(WriteError),
}

/// `DELETE <origin>/api/files/<id>`: the owner removes the file from its post. The console
/// answers `{"ok":true,"text":"<name> was removed"}`; the row stays, with `removed` set. A file
/// removed elsewhere answers 404 `{"ok":false,"error":"missing","detail":"no file <id>"}`.
pub(crate) fn remove(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<Written, RemoveError> {
    let answer = fetch
        .send_with(
            Method::Delete,
            &format!("{origin}/api/files/{id}"),
            &[],
            &[],
        )
        .map_err(|NoAnswer| RemoveError::Failed(WriteError::NoAnswer))?;
    if answer.status == 404 {
        let body: Option<Refused> = serde_json::from_str(&answer.body).ok();
        let why = body.and_then(|r| r.detail.or(r.error));
        return Err(RemoveError::Gone(
            why.unwrap_or_else(|| "Yard answered 404".into()),
        ));
    }
    picture::read_reply(answer).map_err(RemoveError::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    #[test]
    fn a_removed_file_is_deleted_by_id_and_the_console_says_so() {
        let fake = Fake::console();
        fake.answer_writes(200, r#"{"ok":true,"text":"chart.png was removed"}"#);
        let done = remove(&fake, ORIGIN, 7).unwrap();
        assert_eq!(done.text, "chart.png was removed");
        assert_eq!(
            fake.written(),
            [(Method::Delete, format!("{ORIGIN}/api/files/7"), Vec::new())]
        );
    }

    #[test]
    fn a_file_already_gone_is_told_apart_by_its_404() {
        let fake = Fake::console();
        fake.answer_writes(
            404,
            r#"{"ok":false,"error":"missing","detail":"no file 7"}"#,
        );
        assert_eq!(
            remove(&fake, ORIGIN, 7),
            Err(RemoveError::Gone("no file 7".into()))
        );
        fake.answer_writes(
            500,
            r#"{"ok":false,"error":"nope","detail":"the console would not"}"#,
        );
        assert_eq!(
            remove(&fake, ORIGIN, 7),
            Err(RemoveError::Failed(WriteError::Refused(
                "the console would not".into()
            )))
        );
    }

    #[test]
    fn a_name_outside_ascii_is_percent_encoded() {
        assert_eq!(encode("chart.png"), "chart.png");
        assert_eq!(encode("plan é 1.pdf"), "plan%20%C3%A9%201.pdf");
    }

    #[test]
    fn an_upload_sends_the_bytes_and_the_name_and_gives_the_id() {
        let fake = Fake::console();
        fake.answer_uploads(Some((
            200,
            r#"{"id":7,"name":"a b.png","kind":"png","size":3}"#,
        )));
        let id = upload(&fake, ORIGIN, "a b.png", false, b"abc", &|_| {}).unwrap();
        assert_eq!(id, 7);
        assert_eq!(
            fake.uploads(),
            [(
                format!("{ORIGIN}/api/files"),
                "a%20b.png".to_owned(),
                b"abc".to_vec()
            )]
        );
    }

    #[test]
    fn a_refused_upload_says_why() {
        let fake = Fake::console();
        fake.answer_uploads(Some((413, r#"{"error":"size"}"#)));
        assert_eq!(
            upload(&fake, ORIGIN, "big.pdf", false, b"x", &|_| {}),
            Err(WriteError::Refused(
                "this file is too large for Yard".into()
            ))
        );
        fake.answer_uploads(Some((400, r#"{"error":"kind"}"#)));
        assert_eq!(
            upload(&fake, ORIGIN, "a.exe", false, b"x", &|_| {}),
            Err(WriteError::Refused(
                "Yard does not take this kind of file".into()
            ))
        );
        fake.answer_uploads(Some((401, "{}")));
        assert_eq!(
            upload(&fake, ORIGIN, "a.png", false, b"x", &|_| {}),
            Err(WriteError::SignIn)
        );
        fake.lose_writes(false);
        assert_eq!(
            upload(&fake, ORIGIN, "a.png", false, b"x", &|_| {}),
            Err(WriteError::NoAnswer)
        );
    }

    #[test]
    fn the_viewer_s_address_is_the_origin_s() {
        assert_eq!(viewer(ORIGIN, 4), format!("{ORIGIN}/files/4"));
    }

    #[test]
    fn a_file_s_bytes_are_asked_for_by_id() {
        let fake = Fake::console();
        fake.file(3, b"png");
        assert_eq!(get(&fake, ORIGIN, 3).unwrap(), b"png");
        assert_eq!(get(&fake, ORIGIN, 4), Err(ReadError::NotYard));
        assert_eq!(
            fake.asked(),
            [
                format!("{ORIGIN}/api/files/3"),
                format!("{ORIGIN}/api/files/4")
            ]
        );
    }
}
