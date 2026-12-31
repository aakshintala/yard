//! A stand-in for GitHub's REST API, served over HTTP on loopback to a real
//! `yardd` (t-988). It answers the calls the live GitHub port makes through
//! a ticket's passes: the Apps' installation tokens, pull requests, check
//! runs, statuses and Actions runs, issues, comments and labels, and refs.
//! Its state is in memory, in this test process, so it outlives every
//! yardd a case kills; the repo's branches are a bare local remote, which
//! the worker pushes to with plain git, and a merge writes main there.
//! Edit it for: the HTTP and routing every area shares. Each area's answers
//! are in the file of its own below `github/`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use super::hermetic;

#[path = "github/checks.rs"]
mod checks;
#[path = "github/issues.rs"]
mod issues;
#[path = "github/pulls.rs"]
mod pulls;

pub use pulls::Pull;

/// The repo every answer is about.
const REPO: &str = super::harness::REPO;

/// The server: its address, and the state its answers read and change.
pub struct GitHub {
    /// `http://127.0.0.1:<port>`, the config's `[github] api`.
    pub url: String,
    state: Arc<Mutex<State>>,
}

/// What the server holds between calls.
pub struct State {
    /// The bare repository branches are read from and main is merged into.
    remote: PathBuf,
    pulls: Vec<Pull>,
    /// Issue and pull request numbers share one count, as on GitHub.
    next_number: i64,
    /// Comment, label and run ids.
    next_id: i64,
    /// Commit statuses posted, by sha: each context's latest state.
    statuses: BTreeMap<String, BTreeMap<String, String>>,
    /// Comments by issue or pull request number.
    comments: BTreeMap<i64, Vec<Value>>,
    /// Labels by issue or pull request number.
    labels: BTreeMap<i64, Vec<String>>,
    /// The issues filed, as GitHub lists them.
    issues: Vec<Value>,
    milestones: Vec<Value>,
    /// Whether the `ci` run of every commit is still going.
    pub ci_running: bool,
    /// The one release artifact: its commit, its zip and the zip's digest.
    release: Option<(String, PathBuf, String)>,
    /// Every request, as `<METHOD> <path> -> <status>`.
    seen: Vec<String>,
    /// Whether the service is temporarily unavailable.
    offline: bool,
}

/// One request: its method, its path without the query, the query's pairs,
/// its JSON body (`null` when none) and the App its bearer JWT names.
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub body: Value,
    /// The App the bearer is: the id a JWT's `iss` names, or the one an
    /// installation token was made for.
    pub app: Option<u64>,
}

/// An answer: a status and a JSON body.
pub type Answer = (u16, Value);

pub fn not_found(what: &str) -> Answer {
    (404, json!({ "message": format!("Not Found: {what}") }))
}

impl GitHub {
    /// A server on a free loopback port whose repo is the bare `remote`.
    pub fn serve(remote: &Path) -> GitHub {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            remote: remote.to_path_buf(),
            pulls: Vec::new(),
            next_number: 1,
            next_id: 1000,
            statuses: BTreeMap::new(),
            comments: BTreeMap::new(),
            labels: BTreeMap::new(),
            issues: Vec::new(),
            milestones: Vec::new(),
            ci_running: false,
            release: None,
            seen: Vec::new(),
            offline: false,
        }));
        let serving = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = serving.clone();
                std::thread::spawn(move || drop(answer(stream, &state)));
            }
        });
        GitHub { url, state }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Change whether GitHub answers requests.
    pub fn set_offline(&self, offline: bool) {
        self.state().offline = offline;
    }

    /// Every request so far, as `<METHOD> <path> -> <status>`.
    pub fn seen(&self) -> Vec<String> {
        self.state().seen.clone()
    }

    /// The requests answered 404 or 5xx, which a case prints when it fails:
    /// a route this server lacks shows there.
    pub fn refused(&self) -> Vec<String> {
        let seen = self.seen();
        seen.into_iter()
            .filter(|line| line.ends_with("-> 404") || line.contains("-> 5"))
            .collect()
    }

    /// Serve `zip`, whose digest is `digest`, as the release artifact of
    /// the passing run on `commit`. Only the rollback case, which is Linux's,
    /// calls it.
    #[cfg(target_os = "linux")]
    pub fn release(&self, commit: &str, zip: &Path, digest: &str) {
        let release = (commit.to_string(), zip.to_path_buf(), digest.to_string());
        self.state().release = Some(release);
    }

    /// File an issue by hand; its number.
    pub fn file_issue(&self, title: &str, body: &str) -> i64 {
        let asked = json!({ "title": title, "body": body });
        let (_, issue) = issues::file(&mut self.state(), &asked);
        issue["number"].as_i64().unwrap()
    }

    /// Whether issue `number` is open.
    pub fn issue_open(&self, number: i64) -> bool {
        let state = self.state();
        let issue = state.issues.iter().find(|i| i["number"] == number);
        issue.unwrap()["state"] == "open"
    }

    /// The pull requests opened, in order.
    pub fn pulls(&self) -> Vec<Pull> {
        self.state().pulls.clone()
    }
}

impl State {
    /// A new issue or pull request number.
    pub fn number(&mut self) -> i64 {
        self.next_number += 1;
        self.next_number - 1
    }

    /// A new comment, label or run id.
    pub fn id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }

    /// The sha `reference` (a branch or a sha) names on the remote, if any.
    pub fn resolve(&self, reference: &str) -> Option<String> {
        let reference = reference.strip_prefix("heads/").unwrap_or(reference);
        let full = if reference.len() == 40 && reference.chars().all(|c| c.is_ascii_hexdigit()) {
            format!("{reference}^{{commit}}")
        } else {
            format!("refs/heads/{reference}^{{commit}}")
        };
        let out = git(&self.remote, &["rev-parse", "--verify", "--quiet", &full])?;
        Some(out.trim().to_string()).filter(|sha| !sha.is_empty())
    }

    pub fn remote(&self) -> &Path {
        &self.remote
    }
}

/// `git` in the bare `dir`: its stdout when it succeeded.
pub fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = hermetic::command(hermetic::git())
        .arg("--git-dir")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Now, as GitHub writes a time.
pub fn now() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let (year, month, day) = civil(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The date `days` after 1970-01-01 (Howard Hinnant's civil_from_days).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Read one request from `stream`, answer it and close.
fn answer(stream: TcpStream, state: &Mutex<State>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();
    let mut length = 0usize;
    let mut chunked = false;
    let mut bearer = String::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().unwrap_or(0),
            "transfer-encoding" => chunked = value.eq_ignore_ascii_case("chunked"),
            "authorization" => bearer = value.to_string(),
            _ => {}
        }
    }
    let body = if chunked {
        read_chunked(&mut reader)?
    } else {
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        body
    };
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let request = Request {
        method: method.clone(),
        path: path.to_string(),
        query: query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, value)| (decode(name), decode(value)))
            .collect(),
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        app: app_of(&bearer),
    };
    if method == "GET" && path.ends_with("/actions/artifacts/1/zip") {
        let zip = state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .release
            .as_ref()
            .map(|(_, zip, _)| std::fs::read(zip))
            .transpose()?;
        if let Some(zip) = zip {
            let mut stream = stream;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                zip.len()
            )?;
            stream.write_all(&zip)?;
            return stream.flush();
        }
    }
    let (status, reply) = {
        let mut state = state.lock().unwrap_or_else(|poison| poison.into_inner());
        let (status, reply) = if state.offline {
            (503, json!({"message": "Service unavailable"}))
        } else {
            route(&mut state, &request)
        };
        state.seen.push(format!("{method} {target} -> {status}"));
        (status, reply)
    };
    let text = reply.to_string();
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{text}",
        reason(status),
        text.len()
    )?;
    stream.flush()
}

fn read_chunked(reader: &mut impl BufRead) -> std::io::Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let mut size = String::new();
        reader.read_line(&mut size)?;
        let size = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if size == 0 {
            let mut end = String::new();
            reader.read_line(&mut end)?;
            return Ok(body);
        }
        let mut chunk = vec![0; size + 2];
        reader.read_exact(&mut chunk)?;
        body.extend_from_slice(&chunk[..size]);
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        _ => "Status",
    }
}

/// A query value with its `%XX` escapes and `+` read.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The App a bearer is: the `iss` of a JWT, or the App an installation
/// token from [`route`] was made for (`ghs_fake<app>_<n>`).
fn app_of(authorization: &str) -> Option<u64> {
    use base64::Engine;
    let token = authorization.split_whitespace().last()?;
    if let Some(rest) = token.strip_prefix("ghs_fake") {
        return rest.split('_').next()?.parse().ok();
    }
    let claims = token.split('.').nth(1)?;
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(claims)
        .ok()?;
    let claims: Value = serde_json::from_slice(&claims).ok()?;
    match &claims["iss"] {
        Value::String(iss) => iss.parse().ok(),
        iss => iss.as_u64(),
    }
}

/// The answer to `request`, by its area.
fn route(state: &mut State, request: &Request) -> Answer {
    let segments: Vec<&str> = request.path.trim_matches('/').split('/').collect();
    match segments.as_slice() {
        ["app", "installations", installation, "access_tokens"] => (
            201,
            json!({
                "token": format!("ghs_fake{installation}_{}", state.id()),
                "expires_at": "2099-01-01T00:00:00Z",
                "permissions": {},
            }),
        ),
        ["graphql"] => {
            let query = request.body["query"].as_str().unwrap_or_default();
            let id = request.body["variables"]["id"].as_str().unwrap_or_default();
            match query.contains("markPullRequestReadyForReview") {
                true if !pulls::mark_ready(state, id) => (
                    200,
                    json!({ "errors": [{ "message": format!("no pull request {id}") }] }),
                ),
                _ => (200, json!({ "data": {} })),
            }
        }
        ["repos", owner, name, rest @ ..] if format!("{owner}/{name}") == REPO => {
            repo_route(state, request, rest)
        }
        _ => not_found(&request.path),
    }
}

fn repo_route(state: &mut State, request: &Request, rest: &[&str]) -> Answer {
    let method = request.method.as_str();
    match (method, rest) {
        ("GET", []) => (
            200,
            json!({ "full_name": REPO, "default_branch": "main", "allow_auto_merge": false }),
        ),
        ("GET", ["installation"]) => {
            // The agents App is id 1 in the example config, the reviewer 2.
            let slug = issues::login(request.app).trim_end_matches("[bot]");
            (
                200,
                json!({ "id": request.app.unwrap_or(1), "app_slug": slug, "permissions": { "contents": "write" } }),
            )
        }
        (_, ["pulls", ..]) => pulls::route(state, request, &rest[1..]),
        (_, ["issues", ..]) | (_, ["milestones", ..]) => issues::route(state, request, rest),
        _ => checks::route(state, request, rest),
    }
}
