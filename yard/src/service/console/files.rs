//! Files on a post, as the console serves them (`docs/design/console-api.md`,
//! Amendment 2026-12-06 (12), ticket 43): the owner's upload and removal,
//! the bytes to a session with the headers ruled for their kind, the viewer
//! that frames a text kind, a text file's contents as JSON, the figures of
//! an HTML file that names queries, and the browser's report of a load the
//! frame's policy blocked.

use crate::StoreConfig;
use crate::pages::html;
use serde_json::{Value, json};

use super::{
    Answer, Console, FILES, FILES_ONE, LIVE_PROBE, Request, SEALED_CSP, VIEWER, VIEWER_CSP,
    VIEWER_SIGN_IN_CSP, passkey, writes,
};
use crate::store::{FileKind, FileRow, OWNER, Store, StoreError};

impl Console {
    /// Whether the request carries a live session.
    pub(super) fn signed_in(
        &self,
        store: &Store,
        request: &Request<'_>,
    ) -> Result<bool, StoreError> {
        let hash = request
            .session
            .map(|value| crate::service::owner::sha256_hex(value.as_bytes()));
        match hash {
            Some(hash) => Ok(store.session(&hash)?.is_some()),
            None => Ok(false),
        }
    }

    /// `/api/files`, `/api/files/{id}` and its `/text` and `/figures`: the
    /// upload, the bytes, the removal, the text and the live figures. `by` is there only for a write past the tiers.
    pub(super) fn files(&self, request: &Request<'_>, by: Option<&passkey::Admitted>) -> Answer {
        let not_allowed = |allow: &'static str| {
            let mut answer = Answer::error(405, true);
            answer.allow = Some(allow);
            answer
        };
        if request.path == FILES {
            return match (by, request.method) {
                (Some(by), "POST") => self.file_upload(by, request),
                _ => not_allowed("POST"),
            };
        }
        let id = request.path.strip_prefix(FILES_ONE).unwrap_or("");
        match (by, request.method) {
            (_, "GET" | "HEAD") => match id.split_once('/') {
                Some((id, "text")) => self.file_text(request, id),
                Some((id, "figures")) => self.file_live(request, id),
                _ => self.file_get(request, id),
            },
            (Some(by), "DELETE") => self.file_remove(by, id),
            _ => not_allowed("GET, HEAD, DELETE"),
        }
    }

    /// `POST /api/files`: the body is the file's bytes, its name in
    /// `X-Yard-File-Name`. With `?unnamed=1` the sender gave it none: the name
    /// is the client's own. It waits an hour for its post.
    fn file_upload(&self, by: &passkey::Admitted, request: &Request<'_>) -> Answer {
        let Some(name) = request.file_name.and_then(percent_decode) else {
            return writes::Refusal::new(
                400,
                "name the file in X-Yard-File-Name, as percent-encoded UTF-8",
            )
            .answer();
        };
        let unnamed = name.is_empty()
            || super::query_of(request.target)
                .split('&')
                .any(|pair| pair == "unnamed=1");
        let file = self.config.get();
        let done = Store::open_configured(&file, self.clock.clone())
            .map_err(writes::Refusal::from)
            .and_then(|store| {
                let limits = crate::settings::file_limits(&file, &store);
                by.run(&store, || {
                    let add = match unnamed {
                        true => Store::add_unnamed_file,
                        false => Store::add_file,
                    };
                    let row = add(&store, &name, request.body, OWNER, &limits)?;
                    let value = json!({
                        "id": row.id,
                        "name": row.name,
                        "kind": row.kind,
                        "size": row.size,
                    });
                    Ok((value, None))
                })
            });
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    /// `DELETE /api/files/{id}`: the owner removes any file.
    fn file_remove(&self, by: &passkey::Admitted, id: &str) -> Answer {
        let Ok(id) = id.parse::<i64>() else {
            return Answer::error(404, true);
        };
        let done = Store::open_configured(&self.config.get(), self.clock.clone())
            .map_err(writes::Refusal::from)
            .and_then(|store| {
                by.run(&store, || {
                    let row = store.remove_file(id, OWNER)?;
                    let text = format!("{} was removed", row.name);
                    Ok((json!({ "ok": true, "text": text }), None))
                })
            });
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    /// The file `id` for a reader: under `/api/` the one
    /// [`Console::reader`] let past, on the viewer's page a session (401
    /// without one); 404 for an id with no row, a removed file or one whose
    /// bytes are gone.
    fn served(&self, request: &Request<'_>, id: &str) -> Result<FileRow, Box<Answer>> {
        let Ok(id) = id.parse::<i64>() else {
            return Err(Box::new(Answer::error(404, true)));
        };
        let store = Store::open_configured(&self.config.get(), self.clock.clone());
        let api = request.path.starts_with("/api/");
        let found = store.and_then(|store| match api || self.signed_in(&store, request)? {
            false => Ok(Err(Box::new(
                passkey::sign_in("sign in with your passkey").answer(),
            ))),
            true => match store.readable_file(id, OWNER) {
                Ok(row) => Ok(Ok(row)),
                Err(StoreError::File { .. }) => Ok(Err(Box::new(Answer::error(404, true)))),
                Err(error) => Err(error),
            },
        });
        match found {
            Ok(found) => found,
            Err(error) => {
                eprintln!("yardd: console /api/files/{{id}}: {error}");
                Err(Box::new(Answer::error(500, true)))
            }
        }
    }

    /// The bytes of a file [`Console::served`] gave; 404 when they are
    /// gone.
    fn bytes(&self, row: &FileRow) -> Result<Vec<u8>, Box<Answer>> {
        let bytes = Store::open_configured(&self.config.get(), self.clock.clone())
            .and_then(|store| store.file_bytes(row));
        match bytes {
            Ok(bytes) => Ok(bytes),
            Err(StoreError::File { .. }) => Err(Box::new(Answer::error(404, true))),
            Err(error) => {
                eprintln!("yardd: console /api/files/{{id}}: {error}");
                Err(Box::new(Answer::error(500, true)))
            }
        }
    }

    /// `GET /api/files/{id}/text`: a Markdown, plain text, CSV or JSON
    /// file as `{id, name, kind, text}`, never under a type a browser would
    /// run. Any other kind is 404 `kind`.
    fn file_text(&self, request: &Request<'_>, id: &str) -> Answer {
        let row = match self.served(request, id) {
            Ok(row) => row,
            Err(answer) => return *answer,
        };
        if !matches!(
            row.kind,
            FileKind::Markdown | FileKind::Text | FileKind::Csv | FileKind::Json
        ) {
            return writes::Refusal::new(404, "kind").answer();
        }
        let bytes = match self.bytes(&row) {
            Ok(bytes) => bytes,
            Err(answer) => return *answer,
        };
        match String::from_utf8(bytes) {
            Ok(text) => Answer::json(
                200,
                &json!({ "id": row.id, "name": row.name, "kind": row.kind, "text": text }),
            ),
            Err(error) => {
                eprintln!("yardd: console /api/files/{{id}}/text: {error}");
                Answer::error(500, true)
            }
        }
    }

    /// `GET /api/files/{id}/figures`: the results of the queries an HTML
    /// file names ([`Console::file_figures`]); 404 for one that names none.
    fn file_live(&self, request: &Request<'_>, id: &str) -> Answer {
        let row = match self.served(request, id) {
            Ok(row) => row,
            Err(answer) => {
                if let Ok(id) = id.parse() {
                    self.forget_file(id);
                }
                return *answer;
            }
        };
        if row.kind != FileKind::Html {
            return writes::Refusal::new(404, "kind").answer();
        }
        match self.bytes(&row) {
            Ok(html) if html::is_live(&html) => self.file_figures(&row, html::queries(&html)),
            Ok(_) => writes::Refusal::new(404, "the file names no queries").answer(),
            Err(answer) => *answer,
        }
    }

    /// `GET /api/files/{id}`: the bytes, with the kind stored, never one
    /// taken from the upload. A text kind only into the viewer's frame;
    /// any other request for it is sent to the viewer.
    fn file_get(&self, request: &Request<'_>, id: &str) -> Answer {
        let row = match self.served(request, id) {
            Ok(row) => row,
            Err(answer) => return *answer,
        };
        let framed = request.fetch == (Some("iframe"), Some("same-origin"));
        if row.kind.is_text() && !framed {
            let mut answer = Answer::new(303, "text/plain; charset=utf-8", "See Other\n");
            answer.location = Some(format!("{VIEWER}{}", row.id));
            return answer;
        }
        let bytes = match self.bytes(&row) {
            Ok(bytes) => bytes,
            Err(answer) => return *answer,
        };
        let live = row.kind == FileKind::Html && html::is_live(&bytes);
        let mut answer = Answer::new(200, row.kind.mime(), bytes);
        answer.cache = Some("private, immutable");
        let how = match row.kind {
            FileKind::Pdf | FileKind::Other => "attachment",
            _ => "inline",
        };
        answer.disposition = Some(disposition(how, &row.name));
        match row.kind.is_text() {
            true if live => {
                // Never a kept copy, which could carry an older policy.
                answer.cache = Some("no-store");
                answer.csp = Some(LIVE_CSP.to_string());
                answer.no_connections = true;
                answer.frame = Some("SAMEORIGIN");
            }
            true => {
                answer.csp = Some(text_csp(&self.config.get().file_script_hosts()));
                // Framed by the viewer, on this origin.
                answer.frame = Some("SAMEORIGIN");
            }
            false => answer.csp = Some(SEALED_CSP.to_string()),
        }
        answer
    }

    /// `GET /files/{id}`: the viewer. A text kind in one sealed frame; an
    /// image or a PDF sent on to its bytes, which a PDF downloads.
    pub(super) fn viewer(&self, request: &Request<'_>, id: &str) -> Answer {
        let page = |status: u16, title: &str, body: String| {
            let mut answer = Answer::new(
                status,
                "text/html; charset=utf-8",
                format!(
                    "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
                     <meta name=\"viewport\" content=\"width=device-width\">\
                     <title>{}</title><style>html,body{{margin:0;height:100%}}\
                     body{{display:flex;flex-direction:column;font:15px system-ui,sans-serif}}\
                     h1{{font-size:15px;margin:10px 14px}}\
                     iframe{{flex:1;border:0;width:100%;background:#fff}}</style>{body}",
                    escape(title)
                ),
            );
            answer.revalidate = true;
            answer.csp = Some(VIEWER_CSP.to_string());
            answer
        };
        let row = match self.served(request, id) {
            Ok(row) => row,
            // No session: sign in with the passkey here, then the page reloads.
            Err(answer) if answer.status == 401 => {
                let mut answer = page(
                    401,
                    "Sign in",
                    "<h1>Sign in to open this file.</h1>\
                     <p style=\"margin:0 14px\"><button id=\"signin\" type=\"button\">\
                     Sign in with your passkey</button></p>\
                     <p id=\"status\" role=\"status\" style=\"margin:10px 14px\"></p>\
                     <script src=\"/viewer.js\"></script>"
                        .to_string(),
                );
                answer.csp = Some(VIEWER_SIGN_IN_CSP.to_string());
                return answer;
            }
            Err(answer) if answer.status == 404 => {
                return page(404, "Not found", "<h1>This file is not here.</h1>".into());
            }
            Err(answer) => return *answer,
        };
        let live = match row.kind {
            FileKind::Html => match self.bytes(&row) {
                Ok(html) => html::is_live(&html),
                Err(answer) if answer.status == 404 => {
                    return page(404, "Not found", "<h1>This file is not here.</h1>".into());
                }
                Err(answer) => return *answer,
            },
            _ => false,
        };
        let name = escape(&row.name);
        let src = format!("{FILES_ONE}{}", row.id);
        let body = match row.kind.is_text() {
            true => format!(
                "<h1>{name}</h1><iframe sandbox=\"allow-scripts\" src=\"{src}\" title=\"{name}\"></iframe>"
            ),
            false => format!(
                "<meta http-equiv=\"refresh\" content=\"0;url={src}\"><h1>{name}</h1>\
                 <p style=\"margin:0 14px\"><a href=\"{src}\">Open {name}</a></p>"
            ),
        };
        if !live {
            return page(200, &row.name, body);
        }
        // The figures' state is told here, outside what the file can draw on.
        // The script is before the frame, so it sees the frame's every load,
        // and gives the frame its address once the browser's seal is shown.
        let body = format!(
            "<p id=\"figures\" role=\"status\" style=\"margin:0 14px 10px\">Reading figures…</p>\
             <script src=\"/live_file.js\"></script><h1>{name}</h1>\
             <iframe id=\"file\" sandbox=\"allow-scripts\" data-src=\"{src}\" title=\"{name}\"></iframe>"
        );
        let mut answer = page(200, &row.name, body);
        answer.csp = Some(live_viewer_csp(request.host, row.id));
        answer
    }

    /// `POST /api/files/blocked`: a browser's report that a file's policy
    /// blocked a load. Only a report whose blocked address and file parse
    /// is taken; it stores the host and the file, at most once a minute for
    /// a file.
    pub(super) fn file_blocked(&self, method: &str, body: &[u8]) -> Answer {
        if method != "POST" {
            let mut answer = Answer::error(405, true);
            answer.allow = Some("POST");
            return answer;
        }
        let Some((file, host)) = blocked_report(body) else {
            return writes::Refusal::new(400, "not a report of a blocked load from a file")
                .answer();
        };
        let written = Store::open_configured(&self.config.get(), self.clock.clone())
            .and_then(|store| store.file_blocked(file, &host));
        match written {
            Ok(_) => Answer::json(200, &json!({ "ok": true })),
            Err(error) => {
                eprintln!("yardd: console {}: {error}", super::FILES_BLOCKED);
                Answer::error(500, true)
            }
        }
    }
}

/// The policy an HTML file with live figures is served with: its own script
/// and style run sealed, and it loads nothing from anywhere, listed or not,
/// since an address can carry a figure out. It has no `report-uri`: no host
/// could be listed for it.
const LIVE_CSP: &str = "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; \
     style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none'";

/// The policy of the viewer's page around such a file: it runs yardd's own
/// script, which reads the figures here, and its frame holds that one file
/// and no other address of this console, whose files may load from listed
/// hosts. `host` is a name the console answers to; without one the frame
/// shows nothing.
fn live_viewer_csp(host: Option<&str>, id: i64) -> String {
    let frame = host.map_or("'none'".to_string(), |host| {
        format!(
            "{host}{} {host}{FILES_ONE}{id}",
            super::get::Route::LiveProbe.name()
        )
    });
    format!(
        "default-src 'none'; script-src 'self'; connect-src 'self'; \
         style-src 'unsafe-inline'; frame-src {frame}"
    )
}

/// `GET /live_probe`: yardd's own page for the viewer of a file with live
/// figures. It is sealed as such a file is, but its policy lets it ask this
/// console, so a request that leaves it shows a browser that does not
/// follow `Connection-Allowlist`. It holds nothing.
pub(super) fn live_probe(host: Option<&str>) -> Answer {
    let mut answer = Answer::asset("text/html; charset=utf-8", LIVE_PROBE);
    // As for the file: never a kept copy, which could carry older headers.
    answer.cache = Some("no-store");
    answer.csp = Some(format!(
        "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; connect-src {}",
        host.unwrap_or("'none'")
    ));
    answer.no_connections = true;
    answer.frame = Some("SAMEORIGIN");
    answer
}

/// The policy a text kind is served with: its script runs sealed, and loads
/// only from `hosts`, over https.
pub(super) fn text_csp(hosts: &[String]) -> String {
    let listed: String = hosts
        .iter()
        .map(|host| format!(" https://{host}"))
        .collect();
    format!(
        "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'{listed}; \
         style-src 'unsafe-inline'{listed}; img-src data:; font-src data:{listed}; \
         report-uri {}",
        super::FILES_BLOCKED
    )
}

/// A `Content-Disposition` naming the file: an ASCII name for any reader,
/// and the UTF-8 one in `filename*`.
fn disposition(how: &str, name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| match c {
            ' '..='~' if c != '"' && c != '\\' => c,
            _ => '_',
        })
        .collect();
    format!(
        "{how}; filename=\"{ascii}\"; filename*=UTF-8''{}",
        percent_encode(name)
    )
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Percent-decoded UTF-8, or `None` for a bad escape or bytes that are not
/// UTF-8.
pub(super) fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                at += 3;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The file and the blocked host of a CSP report (`report-uri`'s
/// `{"csp-report": {...}}`), or `None` when either does not parse.
pub(super) fn blocked_report(body: &[u8]) -> Option<(i64, String)> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let report = value.get("csp-report")?;
    let blocked = report.get("blocked-uri")?.as_str()?;
    let document = report.get("document-uri")?.as_str()?;
    let host = url_host(blocked)?;
    let path = url_path(document)?;
    let file = path.strip_prefix(FILES_ONE)?.parse::<i64>().ok()?;
    Some((file, host))
}

/// The host of an absolute `http`, `https`, `ws` or `wss` address, in
/// lower case, without its port. An address that does not parse, a port that
/// is not a number and a host that is empty give `None`.
fn url_host(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    parsed.host_str().map(str::to_ascii_lowercase)
}

/// The path of an absolute address, without query or fragment.
fn url_path(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    parsed.has_host().then(|| parsed.path().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_parses_only_with_its_file_and_blocked_host() {
        let report = |blocked: &str, document: &str| {
            json!({ "csp-report": { "blocked-uri": blocked, "document-uri": document } })
                .to_string()
        };
        assert_eq!(
            blocked_report(
                report(
                    "https://Evil.example:8443/x.js?a=1",
                    "http://localhost:7878/api/files/12"
                )
                .as_bytes()
            ),
            Some((12, "evil.example".to_string()))
        );
        for (blocked, document) in [
            ("inline", "http://localhost/api/files/12"),
            ("https://evil.example/x", "http://localhost/files/12"),
            ("https://evil.example/x", "http://localhost/api/files/x"),
            ("data:text/plain,hi", "http://localhost/api/files/12"),
            // A port that is not a number or out of range, and a document address
            // that does not parse.
            (
                "https://evil.example:invalid/x",
                "http://localhost/api/files/12",
            ),
            (
                "https://evil.example:99999/x",
                "http://localhost/api/files/12",
            ),
            ("https://evil.example/x", "http://local host:x/api/files/12"),
        ] {
            assert_eq!(blocked_report(report(blocked, document).as_bytes()), None);
        }
        assert_eq!(blocked_report(b"{not json"), None);
    }

    #[test]
    fn a_name_is_percent_decoded_and_named_in_both_forms() {
        assert_eq!(
            percent_decode("r%C3%A4k%20a.html").as_deref(),
            Some("räk a.html")
        );
        assert_eq!(percent_decode("%FF"), None);
        assert_eq!(percent_decode("%4"), None);
        assert_eq!(
            disposition("inline", "räk \"a\".png"),
            "inline; filename=\"r_k _a_.png\"; filename*=UTF-8''r%C3%A4k%20%22a%22.png"
        );
    }
}
