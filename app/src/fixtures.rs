//! The console's own fixtures, one file per read under `src/fixtures/`, and a fake console that
//! serves them.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};

use crate::client::{Answer, Bytes, Fetch, Method, NoAnswer};

/// A file of the console's fixtures, `yard/console/fixtures/<path>`.
macro_rules! fixture {
    ($path:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../yard/console/fixtures/",
            $path
        ))
    };
}

/// The list of reads. Each `src/fixtures/<read>.rs` holds its fixtures and
/// `pub fn serve(path: &str) -> Option<&'static str>`, the body the console gives for `path`.
/// A new read adds one line here.
macro_rules! reads {
    ($($read:ident),* $(,)?) => {
        $(pub mod $read;)*

        const SERVES: &[fn(&str) -> Option<&'static str>] = &[$($read::serve),*];
    };
}

reads! {
    direct,
    nav,
    needs_you,
    system,
    thread,
    topics,
}

enum Mode {
    /// Serves the fixtures by path, and 404 for anything else.
    Console,
    /// Never answers.
    Silent,
    /// Gives the same answer to everything.
    Answering(u16, String),
}

/// A console in memory. It records every URL asked for and every write.
pub struct Fake {
    mode: Mutex<Mode>,
    asked: Mutex<Vec<String>>,
    /// Bodies served in place of a fixture, by path.
    bodies: Mutex<HashMap<String, String>>,
    /// Pictures, by path with its query.
    pictures: Mutex<HashMap<String, Vec<u8>>>,
    written: Mutex<Vec<(Method, String, Vec<u8>)>>,
    /// Paths a write needs signing for: sent plain, it is refused 401 `challenge_required`.
    signing: Mutex<Vec<String>>,
    /// Every challenge asked for: the request body, and the answer to each.
    challenges: Mutex<Vec<String>>,
    challenge: Mutex<(u16, String)>,
    /// The assertion the device gives, or why it gives none.
    passkey: Mutex<Result<String, String>>,
    /// The header each signed write carried, as `name: value`, by URL.
    headers: Mutex<Vec<(String, String)>>,
    /// The answer to every write.
    writes: Mutex<(u16, String)>,
    /// A write that is lost: `Some(true)` is stored and never answered, `Some(false)` never
    /// reaches the console.
    lost: Mutex<Option<bool>>,
    /// What a stored write changes: each body is served at its path from then on.
    after: Mutex<Vec<(String, String)>>,
    /// While set, a write is recorded but its answer is held back.
    writes_held: (Mutex<bool>, Condvar),
    /// Every upload: its URL, its `X-Yard-File-Name` and its bytes.
    uploads: Mutex<Vec<(String, String, Vec<u8>)>>,
    /// The answer to every upload, or `None` to store each under the next id.
    upload_answer: Mutex<Option<(u16, String)>>,
    /// Uploads wait here, half sent, while it holds true.
    held: (Mutex<bool>, Condvar),
    /// How many uploads have reported half sent.
    halfway: (Mutex<u32>, Condvar),
}

impl Fake {
    fn new(mode: Mode) -> Fake {
        Fake {
            mode: Mutex::new(mode),
            asked: Mutex::new(Vec::new()),
            bodies: Mutex::default(),
            pictures: Mutex::default(),
            written: Mutex::default(),
            signing: Mutex::default(),
            challenges: Mutex::default(),
            challenge: Mutex::new((200, r#"{"id":"c-1","assertion":false}"#.into())),
            passkey: Mutex::new(Err("this device cannot sign with your passkey yet".into())),
            headers: Mutex::default(),
            writes: Mutex::new((200, "{\"ok\":true}".into())),
            lost: Mutex::new(None),
            after: Mutex::default(),
            writes_held: (Mutex::new(false), Condvar::new()),
            uploads: Mutex::default(),
            upload_answer: Mutex::default(),
            held: (Mutex::new(false), Condvar::new()),
            halfway: (Mutex::new(0), Condvar::new()),
        }
    }

    /// Serves `bytes` as file `id`.
    pub fn file(&self, id: u64, bytes: &[u8]) {
        self.pictures
            .lock()
            .unwrap()
            .insert(format!("/api/files/{id}"), bytes.to_vec());
    }

    /// From now on, answer every upload with `status` and `body`; `None` stores each under the
    /// next id.
    pub fn answer_uploads(&self, answer: Option<(u16, &str)>) {
        *self.upload_answer.lock().unwrap() = answer.map(|(s, b)| (s, b.to_owned()));
    }

    /// Holds every upload half sent until [`Fake::release_uploads`].
    pub fn hold_uploads(&self) {
        *self.held.0.lock().unwrap() = true;
    }

    /// Blocks until an upload has reported half sent: a condition, not a clock.
    pub fn wait_for_half_sent(&self) {
        let mut n = self.halfway.0.lock().unwrap();
        while *n == 0 {
            n = self.halfway.1.wait(n).unwrap();
        }
    }

    pub fn release_uploads(&self) {
        *self.held.0.lock().unwrap() = false;
        self.held.1.notify_all();
    }

    /// Every upload: its URL, its encoded name and its bytes.
    pub fn uploads(&self) -> Vec<(String, String, Vec<u8>)> {
        self.uploads.lock().unwrap().clone()
    }

    /// From now on, serve `body` at `path` in place of its fixture.
    pub fn serve(&self, path: &str, body: impl Into<String>) {
        self.bodies
            .lock()
            .unwrap()
            .insert(path.to_owned(), body.into());
    }

    /// Serves `bytes` as the picture of `name` at `hash`.
    pub fn picture(&self, name: &str, hash: &str, bytes: &[u8]) {
        self.pictures
            .lock()
            .unwrap()
            .insert(format!("/api/pictures/{name}?v={hash}"), bytes.to_vec());
    }

    /// From now on, answer every write with `status` and `body`.
    pub fn answer_writes(&self, status: u16, body: &str) {
        *self.lost.lock().unwrap() = None;
        *self.writes.lock().unwrap() = (status, body.to_owned());
    }

    /// From now on, lose every write: with `stored` the console keeps it and its answer is lost,
    /// else it never arrives. Either way the sender hears nothing.
    pub fn lose_writes(&self, stored: bool) {
        *self.lost.lock().unwrap() = Some(stored);
    }

    /// Holds back the answer to every write, once it is recorded, until `release_writes`.
    pub fn hold_writes(&self) {
        *self.writes_held.0.lock().unwrap() = true;
    }

    /// Lets the held answers go.
    pub fn release_writes(&self) {
        *self.writes_held.0.lock().unwrap() = false;
        self.writes_held.1.notify_all();
    }

    /// From now on, when a write is stored serve `body` at `path`, as the console's list would
    /// then read.
    pub fn after_write(&self, path: &str, body: impl Into<String>) {
        self.after
            .lock()
            .unwrap()
            .push((path.to_owned(), body.into()));
    }

    /// From now on, a write to a URL holding `path` is refused as needing a challenge unless it
    /// is signed.
    pub fn require_signing(&self, path: &str) {
        self.signing.lock().unwrap().push(path.to_owned());
    }

    /// From now on, answer a request for a challenge with `status` and `body`.
    pub fn answer_challenges(&self, status: u16, body: &str) {
        *self.challenge.lock().unwrap() = (status, body.to_owned());
    }

    /// From now on, the device signs with `assertion`.
    pub fn sign_with(&self, assertion: &str) {
        *self.passkey.lock().unwrap() = Ok(assertion.to_owned());
    }

    /// Every request for a challenge: its body.
    pub fn challenges(&self) -> Vec<String> {
        self.challenges.lock().unwrap().clone()
    }

    /// The header of each signed write, as `name: value`, by URL.
    pub fn headers(&self) -> Vec<(String, String)> {
        self.headers.lock().unwrap().clone()
    }

    /// Every write: its method, URL and body.
    pub fn written(&self) -> Vec<(Method, String, Vec<u8>)> {
        self.written.lock().unwrap().clone()
    }

    fn write(&self, method: Method, url: &str, body: &[u8]) -> Result<Answer, NoAnswer> {
        let lost = *self.lost.lock().unwrap();
        if lost == Some(false) {
            return Err(NoAnswer);
        }
        self.written
            .lock()
            .unwrap()
            .push((method, url.to_owned(), body.to_vec()));
        for (path, body) in self.after.lock().unwrap().clone() {
            self.serve(&path, body);
        }
        if lost.is_some() {
            return Err(NoAnswer);
        }
        let mut held = self.writes_held.0.lock().unwrap();
        while *held {
            held = self.writes_held.1.wait(held).unwrap();
        }
        drop(held);
        let (status, body) = self.writes.lock().unwrap().clone();
        Ok(Answer { status, body })
    }

    pub fn console() -> Fake {
        Fake::new(Mode::Console)
    }

    pub fn silent() -> Fake {
        Fake::new(Mode::Silent)
    }

    pub fn answering(status: u16, body: &str) -> Fake {
        Fake::new(Mode::Answering(status, body.to_owned()))
    }

    /// From now on, answer nothing.
    pub fn fall_silent(&self) {
        *self.mode.lock().unwrap() = Mode::Silent;
    }

    /// From now on, serve the fixtures.
    pub fn come_back(&self) {
        *self.mode.lock().unwrap() = Mode::Console;
    }

    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

/// The path of `url`, with its query.
fn path(url: &str) -> String {
    url.splitn(4, '/')
        .nth(3)
        .map(|p| format!("/{p}"))
        .unwrap_or_default()
}

impl Fetch for Fake {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.asked.lock().unwrap().push(url.to_owned());
        let path = path(url);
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
            Mode::Console => match SERVES.iter().find_map(|serve| serve(&path)) {
                Some(body) => ok(body),
                None => Ok(Answer {
                    status: 404,
                    body: "{\"error\":\"not_found\"}".into(),
                }),
            },
        }
    }

    fn get_bytes(&self, url: &str) -> Result<Bytes, NoAnswer> {
        self.asked.lock().unwrap().push(url.to_owned());
        if matches!(*self.mode.lock().unwrap(), Mode::Silent) {
            return Err(NoAnswer);
        }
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

    fn send(&self, method: Method, url: &str, body: &[u8]) -> Result<Answer, NoAnswer> {
        if matches!(*self.mode.lock().unwrap(), Mode::Silent) {
            return Err(NoAnswer);
        }
        if url.ends_with("/auth/challenge") {
            self.challenges
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(body).into_owned());
            let (status, body) = self.challenge.lock().unwrap().clone();
            return Ok(Answer { status, body });
        }
        if self
            .signing
            .lock()
            .unwrap()
            .iter()
            .any(|p| url.contains(p.as_str()))
        {
            self.written
                .lock()
                .unwrap()
                .push((method, url.to_owned(), body.to_vec()));
            return Ok(Answer {
                status: 401,
                body: r#"{"ok":false,"error":"challenge_required","detail":"this needs a one-use challenge from /auth/challenge"}"#.into(),
            });
        }
        self.write(method, url, body)
    }

    fn send_signed(
        &self,
        url: &str,
        body: &[u8],
        (name, value): (&str, &str),
    ) -> Result<Answer, NoAnswer> {
        if matches!(*self.mode.lock().unwrap(), Mode::Silent) {
            return Err(NoAnswer);
        }
        self.headers
            .lock()
            .unwrap()
            .push((url.to_owned(), format!("{name}: {value}")));
        self.write(Method::Json, url, body)
    }

    fn assertion(&self, _options: &serde_json::Value) -> Result<String, String> {
        self.passkey.lock().unwrap().clone()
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
