//! The fake console the tests read through, serving the fixtures, and its fake passkeys.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};

use serde_json::{Value, json};

use super::*;
use crate::client::{Answer, Bytes, Fetch, Method, NoAnswer};
use crate::platform::{Passkey, PasskeyError};

enum Mode {
    /// Serves the fixtures by path, and 404 for anything else.
    Console,
    /// Never answers.
    Silent,
    /// Gives the same answer to everything.
    Answering(u16, String),
}

/// A console in memory. It records every URL asked for and every write.
pub(crate) struct Fake {
    mode: Mutex<Mode>,
    asked: Mutex<Vec<String>>,
    /// Reads whose answer is built and handed back, by URL.
    answered: Mutex<Vec<String>>,
    /// Bodies served in place of a fixture, by path.
    bodies: Mutex<HashMap<String, String>>,
    /// Pictures, by path with its query.
    pictures: Mutex<HashMap<String, Vec<u8>>>,
    written: Mutex<Vec<(Method, String, Vec<u8>)>>,
    /// Holds writes before they are recorded, to model a delayed sender.
    before_write: (Mutex<bool>, Condvar),
    /// Paths a write needs signing for: sent plain, it is refused 401 `challenge_required`.
    signing: Mutex<Vec<String>>,
    /// Every challenge asked for: the request body, and the answer to each.
    challenges: Mutex<Vec<String>>,
    challenge: Mutex<Option<(u16, String)>>,
    /// The header each signed write carried, as `name: value`, by URL.
    headers: Mutex<Vec<(String, String)>>,
    /// The answer to every write.
    writes: Mutex<(u16, String)>,
    /// A write that is lost: `Some(true)` is stored and never answered, `Some(false)` never
    /// reaches the console.
    lost: Mutex<Option<bool>>,
    /// What a stored write changes, as `(write, path, body)`: once a write to `write` is
    /// stored, `body` is served at `path` from then on. Any other write changes nothing.
    after: Mutex<Vec<(String, String, String)>>,
    /// The URL of each write once its after-pages were served: see [`Fake::handled`].
    handled: (Mutex<Vec<String>>, Condvar),
    /// The challenges given and not yet used, by id: the path and body each was asked for.
    issued: Mutex<HashMap<String, (String, String)>>,
    /// Every challenge asked for, as `(path, body)`.
    challenged: Mutex<Vec<(String, String)>>,
    /// Answer challenges as a console with `signed_writes` on does.
    assertion: Mutex<bool>,
    /// The session tokens the app holds, by origin, sent as `Authorization: Bearer` to that
    /// origin alone.
    token: Mutex<HashMap<String, String>>,
    /// Each write's headers, the token's among them, in the order of [`Fake::written`].
    heads: Mutex<Vec<Vec<(String, String)>>>,
    /// The answers to `/auth/` paths, by path: each is given once and the last one stays.
    auth: Mutex<HashMap<String, Vec<(u16, String)>>>,
    /// The token of the console's live session: with one, a write under `/api/` that does not
    /// carry it is 401 `sign_in`.
    session: Mutex<Option<String>>,
    /// While set, a read under `/api/` that does not carry the live session's token is 401
    /// `sign_in`, as every read is on a console (console-api.md, "Every read wants a reader").
    readers: Mutex<bool>,
    /// While set, a write is recorded but its answer is held back.
    writes_held: (Mutex<bool>, Condvar),
    /// While set, a read of this path is recorded but its answer is held back.
    reads_held: (Mutex<Vec<String>>, Condvar),
    /// The next read of this path is held, then answered with this body whatever is served by then.
    held_next: Mutex<Option<(String, String)>>,
    /// While set, the read held by `held_next` waits.
    next_held: (Mutex<bool>, Condvar),
    blocked: Mutex<usize>,
    /// A read whose path starts with this is answered with the status.
    failing: Mutex<Option<(String, u16)>>,
    /// A read whose path starts with this waits the duration, as one the client gives up on,
    /// then has no answer.
    timing_out: Mutex<Option<(String, std::time::Duration)>>,
    /// Every upload: its URL, its `X-Yard-File-Name` and its bytes.
    uploads: Mutex<Vec<(String, String, Vec<u8>)>>,
    /// The answer to every upload, or `None` to store each under the next id.
    upload_answer: Mutex<Option<(u16, String)>>,
    /// Uploads wait here, half sent, while it holds true.
    held: (Mutex<bool>, Condvar),
    /// How many uploads have reported half sent.
    halfway: (Mutex<u32>, Condvar),
    /// How many writes have reached `store`, lost ones among them: counted once each is settled.
    tried: (Mutex<u32>, Condvar),
}

impl Fake {
    fn new(mode: Mode) -> Fake {
        Fake {
            mode: Mutex::new(mode),
            asked: Mutex::new(Vec::new()),
            answered: Mutex::new(Vec::new()),
            bodies: Mutex::default(),
            pictures: Mutex::default(),
            written: Mutex::default(),
            before_write: (Mutex::new(false), Condvar::new()),
            signing: Mutex::default(),
            challenges: Mutex::default(),
            challenge: Mutex::new(None),
            headers: Mutex::default(),
            writes: Mutex::new((200, "{\"ok\":true}".into())),
            lost: Mutex::new(None),
            after: Mutex::default(),
            handled: (Mutex::default(), Condvar::new()),
            issued: Mutex::default(),
            challenged: Mutex::default(),
            assertion: Mutex::new(false),
            token: Mutex::default(),
            heads: Mutex::default(),
            auth: Mutex::default(),
            session: Mutex::default(),
            readers: Mutex::default(),
            writes_held: (Mutex::new(false), Condvar::new()),
            reads_held: (Mutex::new(Vec::new()), Condvar::new()),
            held_next: Mutex::new(None),
            next_held: (Mutex::new(false), Condvar::new()),
            blocked: Mutex::new(0),
            failing: Mutex::new(None),
            timing_out: Mutex::new(None),
            uploads: Mutex::default(),
            upload_answer: Mutex::default(),
            held: (Mutex::new(false), Condvar::new()),
            halfway: (Mutex::new(0), Condvar::new()),
            tried: (Mutex::new(0), Condvar::new()),
        }
    }

    /// From now on, answer a challenge as a console with `signed_writes` on does: it asks for
    /// the passkey.
    pub(crate) fn require_assertion(&self) {
        *self.assertion.lock().unwrap() = true;
    }

    /// From now on, answer `path` under `/auth/` with `status` and `body`.
    pub(crate) fn answer_auth(&self, path: &str, status: u16, body: &str) {
        self.answer_auth_each(path, status, &[body]);
    }

    /// Answers `path` under `/auth/` with each of `bodies` in turn, then the last from then on.
    pub(crate) fn answer_auth_each(&self, path: &str, status: u16, bodies: &[&str]) {
        let answers = bodies.iter().map(|b| (status, (*b).to_owned())).collect();
        self.auth.lock().unwrap().insert(path.to_owned(), answers);
    }

    /// Answers the writes to `path` with `answers` in turn, the last one from then on.
    pub(crate) fn answer_each(&self, path: &str, answers: &[(u16, &str)]) {
        let answers = answers.iter().map(|(s, b)| (*s, (*b).to_owned())).collect();
        self.auth.lock().unwrap().insert(path.to_owned(), answers);
    }

    /// From now on, take a write under `/api/` only with `token` as its bearer, and answer any
    /// other with 401 `sign_in`.
    pub(crate) fn require_session(&self, token: &str) {
        *self.session.lock().unwrap() = Some(token.to_owned());
    }

    /// From now on, answer a read under `/api/` 401 `sign_in` unless it carries the token
    /// [`Fake::require_session`] named.
    pub(crate) fn require_reader(&self) {
        *self.readers.lock().unwrap() = true;
    }

    /// Each write's headers.
    pub(crate) fn heads(&self) -> Vec<Vec<(String, String)>> {
        self.heads.lock().unwrap().clone()
    }

    /// The token the app holds for `origin`.
    pub(crate) fn token(&self, origin: &str) -> Option<String> {
        self.token.lock().unwrap().get(origin).cloned()
    }

    /// Serves `bytes` as file `id`.
    pub(crate) fn file(&self, id: u64, bytes: &[u8]) {
        self.pictures
            .lock()
            .unwrap()
            .insert(format!("/api/files/{id}"), bytes.to_vec());
    }

    /// From now on, answer every upload with `status` and `body`; `None` stores each under the
    /// next id.
    pub(crate) fn answer_uploads(&self, answer: Option<(u16, &str)>) {
        *self.upload_answer.lock().unwrap() = answer.map(|(s, b)| (s, b.to_owned()));
    }

    /// Holds every upload half sent until [`Fake::release_uploads`].
    pub(crate) fn hold_uploads(&self) {
        *self.held.0.lock().unwrap() = true;
    }

    /// Blocks until an upload has reported half sent: a condition, not a clock.
    pub(crate) fn wait_for_half_sent(&self) {
        let mut n = self.halfway.0.lock().unwrap();
        while *n == 0 {
            n = self.halfway.1.wait(n).unwrap();
        }
    }

    /// Waits until `n` writes have been sent, lost ones among them: a condition, not a clock.
    /// False if `limit` passes first.
    pub(crate) fn wait_for_writes(&self, n: u32, limit: std::time::Duration) -> bool {
        let tried = self.tried.0.lock().unwrap();
        let (tried, _) = self
            .tried
            .1
            .wait_timeout_while(tried, limit, |t| *t < n)
            .unwrap();
        *tried >= n
    }

    fn count_try(&self) {
        *self.tried.0.lock().unwrap() += 1;
        self.tried.1.notify_all();
    }

    pub(crate) fn release_uploads(&self) {
        *self.held.0.lock().unwrap() = false;
        self.held.1.notify_all();
    }

    /// Every challenge asked for, as `(path, body)` of the write it was for.
    pub(crate) fn challenged(&self) -> Vec<(String, String)> {
        self.challenged.lock().unwrap().clone()
    }

    /// Every upload: its URL, its encoded name and its bytes.
    pub(crate) fn uploads(&self) -> Vec<(String, String, Vec<u8>)> {
        self.uploads.lock().unwrap().clone()
    }

    /// From now on, serve `body` at `path` in place of its fixture.
    pub(crate) fn serve(&self, path: &str, body: impl Into<String>) {
        self.bodies
            .lock()
            .unwrap()
            .insert(path.to_owned(), body.into());
    }

    /// Serves `bytes` as the picture of `name` at `hash`.
    pub(crate) fn picture(&self, name: &str, hash: &str, bytes: &[u8]) {
        self.pictures
            .lock()
            .unwrap()
            .insert(format!("/api/pictures/{name}?v={hash}"), bytes.to_vec());
    }

    /// Serves `bytes` as the close-up of `name` at `hash`.
    pub fn small_picture(&self, name: &str, hash: &str, bytes: &[u8]) {
        self.pictures.lock().unwrap().insert(
            format!("/api/pictures/{name}?small=1&v={hash}"),
            bytes.to_vec(),
        );
    }

    /// From now on, answer every write with `status` and `body`.
    pub(crate) fn answer_writes(&self, status: u16, body: &str) {
        *self.lost.lock().unwrap() = None;
        *self.writes.lock().unwrap() = (status, body.to_owned());
    }

    /// From now on, lose every write: with `stored` the console keeps it and its answer is lost,
    /// else it never arrives. Either way the sender hears nothing.
    pub(crate) fn lose_writes(&self, stored: bool) {
        *self.lost.lock().unwrap() = Some(stored);
    }

    /// Holds writes before they reach the console.
    pub(crate) fn hold_before_write(&self) {
        *self.before_write.0.lock().unwrap() = true;
    }

    /// Lets writes reach the console.
    pub(crate) fn release_before_write(&self) {
        *self.before_write.0.lock().unwrap() = false;
        self.before_write.1.notify_all();
    }

    /// Holds back the answer to every write, once it is recorded, until `release_writes`.
    pub(crate) fn hold_writes(&self) {
        *self.writes_held.0.lock().unwrap() = true;
    }

    /// Holds back the answer to every read of `path`, once it is recorded, until `release_reads`.
    /// From now on answer a read of a path that starts with `prefix` with `status`, or with no
    /// answer at all for status 0 (a timeout); `None` stops.
    pub(crate) fn fail_reads(&self, prefix: &str, status: Option<u16>) {
        *self.failing.lock().unwrap() = status.map(|s| (prefix.to_owned(), s));
    }

    /// From now on a read of a path that starts with `prefix` waits `stall`, as a read does that
    /// the client gives up on at its limit, then has no answer; `None` stops.
    pub(crate) fn time_out_reads(&self, prefix: &str, stall: Option<std::time::Duration>) {
        *self.timing_out.lock().unwrap() = stall.map(|d| (prefix.to_owned(), d));
    }

    /// How many reads are held back now, past being recorded.
    pub(crate) fn blocked(&self) -> usize {
        *self.blocked.lock().unwrap()
    }

    pub(crate) fn hold_reads(&self, path: &str) {
        *self.reads_held.0.lock().unwrap() = vec![path.to_owned()];
    }

    /// Waits while the reads of `path` are held.
    fn wait_held(&self, path: &str) {
        let mut held = self.reads_held.0.lock().unwrap();
        if held.iter().any(|p| p == path) {
            *self.blocked.lock().unwrap() += 1;
            while held.iter().any(|p| p == path) {
                held = self.reads_held.1.wait(held).unwrap();
            }
            *self.blocked.lock().unwrap() -= 1;
        }
    }

    /// Holds the reads of `path` as well as those already held.
    pub(crate) fn hold_reads_also(&self, path: &str) {
        self.reads_held.0.lock().unwrap().push(path.to_owned());
    }

    /// Holds the next read of `path` alone, and answers it with `body` once
    /// [`Fake::release_next_read`] lets it go, whatever the console serves by then.
    pub(crate) fn hold_next_read(&self, path: &str, body: impl Into<String>) {
        *self.held_next.lock().unwrap() = Some((path.to_owned(), body.into()));
        *self.next_held.0.lock().unwrap() = true;
    }

    /// Lets the read held by [`Fake::hold_next_read`] go.
    pub(crate) fn release_next_read(&self) {
        *self.next_held.0.lock().unwrap() = false;
        self.next_held.1.notify_all();
    }

    /// Lets the held reads go.
    pub(crate) fn release_reads(&self) {
        self.reads_held.0.lock().unwrap().clear();
        self.reads_held.1.notify_all();
    }

    /// Lets the held answers go.
    pub(crate) fn release_writes(&self) {
        *self.writes_held.0.lock().unwrap() = false;
        self.writes_held.1.notify_all();
    }

    /// From now on, when a write named `write` (its method and path, as `POST /api/topics`) is
    /// stored, serve `body` at `path`, as the console's read would then answer. Any other write,
    /// such as a page's own `/seen` or a `DELETE` of the same path, changes nothing.
    pub(crate) fn after_write(&self, write: &str, path: &str, body: impl Into<String>) {
        self.after
            .lock()
            .unwrap()
            .push((write.to_owned(), path.to_owned(), body.into()));
    }

    /// From now on, a write to a URL holding `path` is refused as needing a challenge unless it
    /// is signed.
    pub(crate) fn require_signing(&self, path: &str) {
        self.signing.lock().unwrap().push(path.to_owned());
    }

    /// From now on, answer a request for a challenge with `status` and `body`.
    pub(crate) fn answer_challenges(&self, status: u16, body: &str) {
        *self.challenge.lock().unwrap() = Some((status, body.to_owned()));
    }

    /// Every request for a challenge: its body.
    pub(crate) fn challenges(&self) -> Vec<String> {
        self.challenges.lock().unwrap().clone()
    }

    /// The header of each signed write, as `name: value`, by URL.
    pub(crate) fn headers(&self) -> Vec<(String, String)> {
        self.headers.lock().unwrap().clone()
    }

    /// Every write: its method, URL and body.
    /// The URLs of the writes the console has finished taking in, after-pages served: unlike
    /// [`Fake::written`], which a write joins as it arrives.
    pub(crate) fn handled(&self) -> Vec<String> {
        self.handled.0.lock().unwrap().clone()
    }

    /// Waits until a write whose URL ends with `suffix` has been handled: stored, and its
    /// after-pages served. A condition, not a clock. False if `limit` passes first.
    pub(crate) fn wait_for_handled(&self, suffix: &str, limit: std::time::Duration) -> bool {
        let handled = self.handled.0.lock().unwrap();
        let (handled, _) = self
            .handled
            .1
            .wait_timeout_while(handled, limit, |h| !h.iter().any(|u| u.ends_with(suffix)))
            .unwrap();
        handled.iter().any(|u| u.ends_with(suffix))
    }

    pub(crate) fn written(&self) -> Vec<(Method, String, Vec<u8>)> {
        self.written.lock().unwrap().clone()
    }

    pub(crate) fn console() -> Fake {
        Fake::new(Mode::Console)
    }

    pub(crate) fn silent() -> Fake {
        Fake::new(Mode::Silent)
    }

    pub(crate) fn answering(status: u16, body: &str) -> Fake {
        Fake::new(Mode::Answering(status, body.to_owned()))
    }

    /// From now on, answer nothing.
    pub(crate) fn fall_silent(&self) {
        *self.mode.lock().unwrap() = Mode::Silent;
    }

    /// From now on, serve the fixtures.
    pub(crate) fn come_back(&self) {
        *self.mode.lock().unwrap() = Mode::Console;
    }

    pub(crate) fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    /// The reads whose answer has been built and returned to the asker (a held read is asked, not
    /// yet answered).
    pub(crate) fn answered(&self) -> Vec<String> {
        self.answered.lock().unwrap().clone()
    }
}

/// Whether a read wants a signed-in session: a ticket's sessions, a run's events and the search
/// of them (console-api.md, Sessions).
fn owner_only(url: &str) -> bool {
    let path = path(url);
    (path.starts_with("/api/tickets/") && path.ends_with("/sessions"))
        || path.starts_with("/api/sessions/")
}

impl Fake {
    /// A read the console answers 401 `sign_in`.
    fn refused(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.asked.lock().unwrap().push(url.to_owned());
        if matches!(*self.mode.lock().unwrap(), Mode::Silent) {
            return Err(NoAnswer);
        }
        Ok(Answer {
            status: 401,
            body: "{\"error\":\"sign_in\"}".into(),
        })
    }

    fn answer_read(&self, url: &str) -> Result<Answer, NoAnswer> {
        let answer = self.answer(url);
        self.answered.lock().unwrap().push(url.to_owned());
        answer
    }

    /// The answer to a read, once any hold on it is let go.
    fn answer(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.asked.lock().unwrap().push(url.to_owned());
        let path = path(url);
        let next = {
            let mut next = self.held_next.lock().unwrap();
            match next.as_ref() {
                Some((held, _)) if *held == path => next.take(),
                _ => None,
            }
        };
        if let Some((_, body)) = next {
            let mut held = self.next_held.0.lock().unwrap();
            while *held {
                held = self.next_held.1.wait(held).unwrap();
            }
            drop(held);
            return Ok(Answer { status: 200, body });
        }
        self.wait_held(&path);
        let stall = match &*self.timing_out.lock().unwrap() {
            Some((prefix, stall)) if path.starts_with(prefix.as_str()) => Some(*stall),
            _ => None,
        };
        if let Some(stall) = stall {
            std::thread::sleep(stall);
            return Err(NoAnswer);
        }
        if let Some((prefix, status)) = &*self.failing.lock().unwrap()
            && path.starts_with(prefix.as_str())
        {
            if *status == 0 {
                return Err(NoAnswer);
            }
            return Ok(Answer {
                status: *status,
                body: "{\"error\":\"boom\"}".into(),
            });
        }
        if let (Mode::Console, Some(body)) = (
            &*self.mode.lock().unwrap(),
            self.bodies.lock().unwrap().get(&path),
        ) {
            return Ok(Answer {
                status: 200,
                body: body.clone(),
            });
        }
        let ok = |body: &str| {
            Ok(Answer {
                status: 200,
                body: body.to_owned(),
            })
        };
        match &*self.mode.lock().unwrap() {
            Mode::Silent => Err(NoAnswer),
            Mode::Answering(status, body) => Ok(Answer {
                status: *status,
                body: body.clone(),
            }),
            Mode::Console => match super::serve(&path) {
                Some(body) => ok(body),
                None => Ok(Answer {
                    status: 404,
                    body: "{\"error\":\"not_found\"}".into(),
                }),
            },
        }
    }
}

impl Fetch for Fake {
    /// A console's reads that want a signed-in session are 401 without its token, which every
    /// read sends, as `Http` does.
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.get_session(url)
    }
    fn get_session(&self, url: &str) -> Result<Answer, NoAnswer> {
        if owner_only(url) && self.token(crate::client::origin_of(url)).is_none() {
            return self.refused(url);
        }
        if *self.readers.lock().unwrap()
            && path(url).starts_with("/api/")
            && self.token(crate::client::origin_of(url)) != *self.session.lock().unwrap()
        {
            return self.refused(url);
        }
        self.answer_read(url)
    }
    fn get_bytes(&self, url: &str) -> Result<Bytes, NoAnswer> {
        self.asked.lock().unwrap().push(url.to_owned());
        if matches!(*self.mode.lock().unwrap(), Mode::Silent) {
            return Err(NoAnswer);
        }
        self.wait_held(&path(url));
        Ok(match self.pictures.lock().unwrap().get(&path(url)) {
            Some(body) => Bytes {
                status: 200,
                body: body.clone(),
            },
            None => Bytes {
                status: 404,
                body: Vec::new(),
            },
        })
    }

    fn set_token(&self, origin: &str, token: Option<String>) {
        let mut tokens = self.token.lock().unwrap();
        match token.filter(|t| !t.is_empty()) {
            Some(token) => tokens.insert(origin.to_owned(), token),
            None => tokens.remove(origin),
        };
    }

    fn send_with(
        &self,
        method: Method,
        url: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> Result<Answer, NoAnswer> {
        if matches!(*self.mode.lock().unwrap(), Mode::Silent) {
            return Err(NoAnswer);
        }
        let path = path(url);
        let scripted = self.auth.lock().unwrap().contains_key(&path);
        if path == "/auth/challenge" && !scripted {
            // A console that answers one thing to everything answers that.
            if let Mode::Answering(status, body) = &*self.mode.lock().unwrap() {
                return Ok(Answer {
                    status: *status,
                    body: body.clone(),
                });
            }
            return Ok(self.challenge(body));
        }
        // An action button's write is one-use: with no challenge the console refuses it.
        if path.starts_with("/api/actions/")
            && let Err(refusal) = self.one_use(&path, body, headers)
        {
            return Ok(refusal);
        }
        self.store(method, url, body, headers)
    }

    fn send_signed(&self, url: &str, body: &[u8], challenge: &str) -> Result<Answer, NoAnswer> {
        if matches!(*self.mode.lock().unwrap(), Mode::Silent) {
            return Err(NoAnswer);
        }
        let asked = self.issued.lock().unwrap().remove(challenge);
        let body_text = String::from_utf8_lossy(body);
        if asked != Some((path(url), body_text.into_owned())) {
            return Ok(Answer {
                status: 401,
                body: r#"{"ok":false,"error":"challenge_required","detail":"the challenge is for another request"}"#.into(),
            });
        }
        self.store(Method::Json, url, body, &[("X-Yard-Challenge", challenge)])
    }

    fn upload(
        &self,
        url: &str,
        name: &str,
        body: &[u8],
        sent: &(dyn Fn(u64) + Sync),
    ) -> Result<Answer, NoAnswer> {
        if matches!(*self.mode.lock().unwrap(), Mode::Silent)
            || *self.lost.lock().unwrap() == Some(false)
        {
            return Err(NoAnswer);
        }
        sent(body.len() as u64 / 2);
        *self.halfway.0.lock().unwrap() += 1;
        self.halfway.1.notify_all();
        let mut held = self.held.0.lock().unwrap();
        while *held {
            held = self.held.1.wait(held).unwrap();
        }
        drop(held);
        sent(body.len() as u64);
        let mut uploads = self.uploads.lock().unwrap();
        uploads.push((url.to_owned(), name.to_owned(), body.to_vec()));
        let (status, body) = match &*self.upload_answer.lock().unwrap() {
            Some(answer) => answer.clone(),
            None => (
                200,
                format!(
                    r#"{{"id":{},"name":"{name}","kind":"png","size":{}}}"#,
                    100 + uploads.len(),
                    body.len()
                ),
            ),
        };
        Ok(Answer { status, body })
    }
}

impl Fake {
    /// `POST /auth/challenge`: one for the request described, or the passkey's options.
    fn challenge(&self, body: &[u8]) -> Answer {
        self.challenges
            .lock()
            .unwrap()
            .push(String::from_utf8_lossy(body).into_owned());
        if let Some((status, body)) = self.challenge.lock().unwrap().clone() {
            return Answer { status, body };
        }
        let Ok(ask) = serde_json::from_slice::<serde_json::Value>(body) else {
            return Answer {
                status: 400,
                body: "{}".into(),
            };
        };
        let (path, text) = (
            ask["path"].as_str().unwrap_or_default().to_owned(),
            ask["body"].as_str().unwrap_or_default().to_owned(),
        );
        let mut asked = self.challenged.lock().unwrap();
        let id = format!("c-{}", asked.len() + 1);
        asked.push((path.clone(), text.clone()));
        self.issued.lock().unwrap().insert(id.clone(), (path, text));
        let body = if *self.assertion.lock().unwrap() {
            format!(r#"{{"publicKey":{{"challenge":"{id}"}},"assertion":true}}"#)
        } else {
            format!(r#"{{"id":"{id}","assertion":false}}"#)
        };
        Answer { status: 200, body }
    }

    /// An action button's write is one-use: it carries the challenge given for this very path and
    /// body, or, when the console wants the passkey, an assertion over that challenge. Each
    /// challenge is good once.
    fn one_use(&self, path: &str, body: &[u8], headers: &[(&str, &str)]) -> Result<(), Answer> {
        let refuse = |detail: &str| Answer {
            status: 401,
            body: format!(r#"{{"ok":false,"error":"challenge_required","detail":"{detail}"}}"#),
        };
        let head = |name: &str| headers.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        // A test that scripts its own challenges is checked by what it scripts: the write need
        // only carry one.
        if self.auth.lock().unwrap().contains_key("/auth/challenge") {
            let one = head("X-Yard-Challenge").or(head("X-Yard-Assertion"));
            return one
                .map(|_| ())
                .ok_or_else(|| refuse("this needs a one-use challenge from /auth/challenge"));
        }
        let given = if let Some(id) = head("X-Yard-Challenge") {
            if *self.assertion.lock().unwrap() {
                return Err(refuse("this console wants the passkey"));
            }
            id.to_owned()
        } else if let Some(assertion) = head("X-Yard-Assertion") {
            use base64::Engine;
            let signed = base64::engine::general_purpose::STANDARD
                .decode(assertion)
                .ok()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                .and_then(|v| v["for"].as_str().map(str::to_owned));
            match signed {
                Some(id) if *self.assertion.lock().unwrap() => id,
                _ => {
                    return Err(refuse(
                        "the assertion is not for a challenge of this console",
                    ));
                }
            }
        } else {
            return Err(refuse(
                "this needs a one-use challenge from /auth/challenge",
            ));
        };
        let asked = self.issued.lock().unwrap().remove(&given);
        let body = String::from_utf8_lossy(body).into_owned();
        if asked != Some((path.to_owned(), body)) {
            return Err(refuse("the challenge is for another request"));
        }
        Ok(())
    }

    /// A write that reached the console: recorded, and answered as every write is.
    fn store(
        &self,
        method: Method,
        url: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> Result<Answer, NoAnswer> {
        let lost = *self.lost.lock().unwrap();
        if lost == Some(false) {
            self.count_try();
            return Err(NoAnswer);
        }
        let mut held = self.before_write.0.lock().unwrap();
        while *held {
            held = self.before_write.1.wait(held).unwrap();
        }
        drop(held);
        self.written
            .lock()
            .unwrap()
            .push((method, url.to_owned(), body.to_vec()));
        self.count_try();
        for (name, value) in headers.iter().filter(|(n, _)| n.starts_with("X-Yard-")) {
            self.headers
                .lock()
                .unwrap()
                .push((url.to_owned(), format!("{name}: {value}")));
        }
        let token = self.token(crate::client::origin_of(url));
        let mut head: Vec<(String, String)> = headers
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect();
        if let Some(token) = &token {
            head.push(("Authorization".into(), format!("Bearer {token}")));
        }
        self.heads.lock().unwrap().push(head);
        let path = path(url);
        if let Some(answers) = self.auth.lock().unwrap().get_mut(&path) {
            let (status, body) = match answers.len() {
                0 | 1 => answers.first().cloned().unwrap_or_default(),
                _ => answers.remove(0),
            };
            return Ok(Answer { status, body });
        }
        let session = self.session.lock().unwrap().clone();
        if path.starts_with("/api/") && session.is_some() && session != token {
            return Ok(Answer {
                status: 401,
                body: r#"{"ok":false,"error":"sign_in","detail":"sign in with your passkey"}"#
                    .into(),
            });
        }
        // A write sent with no challenge or assertion to a path that needs one is refused.
        if headers.is_empty()
            && self
                .signing
                .lock()
                .unwrap()
                .iter()
                .any(|p| url.contains(p.as_str()))
        {
            return Ok(Answer {
                status: 401,
                body: r#"{"ok":false,"error":"challenge_required","detail":"this needs a one-use challenge from /auth/challenge"}"#.into(),
            });
        }
        for (write, read, body) in self.after.lock().unwrap().clone() {
            let verb = if method == Method::Delete {
                "DELETE"
            } else {
                "POST"
            };
            if write == format!("{verb} {path}") {
                self.serve(&read, body);
            }
        }
        self.handled.0.lock().unwrap().push(url.to_owned());
        self.handled.1.notify_all();
        let mut held = self.writes_held.0.lock().unwrap();
        while *held {
            held = self.writes_held.1.wait(held).unwrap();
        }
        drop(held);
        if lost.is_some() {
            return Err(NoAnswer);
        }
        let (status, body) = self.writes.lock().unwrap().clone();
        Ok(Answer { status, body })
    }
}

/// A device's passkey in tests: it signs each challenge as `{"id": "cred", "for": <challenge>}`,
/// or answers as told, and records each challenge it is asked to sign.
#[derive(Default)]
pub(crate) struct Passkeys {
    refuse: Mutex<Option<PasskeyError>>,
    asked: Mutex<Vec<String>>,
    /// The owner's answer, awaited after the challenge is recorded: [`Passkeys::held`].
    hold: Option<Mutex<std::sync::mpsc::Receiver<()>>>,
}

impl Passkeys {
    /// Signs every challenge.
    pub(crate) fn signing() -> Passkeys {
        Passkeys::default()
    }

    /// The owner closes every prompt.
    pub(crate) fn cancelling() -> Passkeys {
        let p = Passkeys::default();
        p.answer(Some(PasskeyError::Cancelled));
        p
    }

    /// Signs, but only once the sender is sent to: the prompt stays up until the owner answers.
    pub(crate) fn held() -> (Passkeys, std::sync::mpsc::Sender<()>) {
        let (answer, hold) = std::sync::mpsc::channel();
        let p = Passkeys {
            hold: Some(Mutex::new(hold)),
            ..Passkeys::default()
        };
        (p, answer)
    }

    /// From now on, refuse with `refuse`, or sign with `None`.
    pub(crate) fn answer(&self, refuse: Option<PasskeyError>) {
        *self.refuse.lock().unwrap() = refuse;
    }

    /// The challenges asked, in turn, a new passkey's as `create:<challenge>`.
    pub(crate) fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    /// Records `challenge` and waits for the owner's answer: `Ok` to go on, or the refusal.
    fn prompt(&self, challenge: String) -> Result<(), PasskeyError> {
        self.asked.lock().unwrap().push(challenge);
        if let Some(hold) = &self.hold {
            let _ = hold.lock().unwrap().recv();
        }
        self.refuse.lock().unwrap().clone().map_or(Ok(()), Err)
    }
}

impl Passkey for Passkeys {
    fn get(&self, options: &Value) -> Result<Value, PasskeyError> {
        let challenge = options["challenge"].as_str().unwrap_or_default().to_owned();
        self.prompt(challenge.clone())?;
        Ok(json!({ "id": "cred", "for": challenge }))
    }

    fn create(&self, options: &Value) -> Result<Value, PasskeyError> {
        let challenge = options["challenge"].as_str().unwrap_or_default().to_owned();
        self.prompt(format!("create:{challenge}"))?;
        Ok(json!({ "id": "new-cred", "made_for": challenge }))
    }
}
