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
    settings,
    system,
    thread,
    tickets,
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
    /// The answer to every write.
    writes: Mutex<(u16, String)>,
    /// A write that is lost: `Some(true)` is stored and never answered, `Some(false)` never
    /// reaches the console.
    lost: Mutex<Option<bool>>,
    /// What a stored write changes: each body is served at its path from then on.
    after: Mutex<Vec<(String, String)>>,
    /// The challenges given and not yet used, by id: the path and body each was asked for.
    challenges: Mutex<HashMap<String, (String, String)>>,
    /// Every challenge asked for, as `(path, body)`.
    challenged: Mutex<Vec<(String, String)>>,
    /// Answer challenges as a console with `signed_writes` on does.
    assertion: Mutex<bool>,
    /// While true a write waits, unanswered, until [`Fake::release_writes`].
    held: (Mutex<bool>, Condvar),
}

impl Fake {
    fn new(mode: Mode) -> Fake {
        Fake {
            mode: Mutex::new(mode),
            asked: Mutex::new(Vec::new()),
            bodies: Mutex::default(),
            pictures: Mutex::default(),
            written: Mutex::default(),
            writes: Mutex::new((200, "{\"ok\":true}".into())),
            lost: Mutex::new(None),
            after: Mutex::default(),
            challenges: Mutex::default(),
            challenged: Mutex::default(),
            assertion: Mutex::new(false),
            held: (Mutex::new(false), Condvar::new()),
        }
    }

    /// From now on, answer a challenge as a console with `signed_writes` on does: it asks for
    /// the passkey.
    pub fn require_assertion(&self) {
        *self.assertion.lock().unwrap() = true;
    }

    /// From now on, hold every write unanswered until [`Fake::release_writes`]: a slow console.
    pub fn hold_writes(&self) {
        *self.held.0.lock().unwrap() = true;
    }

    /// Lets the writes held go on.
    pub fn release_writes(&self) {
        *self.held.0.lock().unwrap() = false;
        self.held.1.notify_all();
    }

    /// Every challenge asked for, as `(path, body)` of the write it was for.
    pub fn challenged(&self) -> Vec<(String, String)> {
        self.challenged.lock().unwrap().clone()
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

    /// From now on, when a write is stored serve `body` at `path`, as the console's list would
    /// then read.
    pub fn after_write(&self, path: &str, body: impl Into<String>) {
        self.after
            .lock()
            .unwrap()
            .push((path.to_owned(), body.into()));
    }

    /// Every write: its method, URL and body.
    pub fn written(&self) -> Vec<(Method, String, Vec<u8>)> {
        self.written.lock().unwrap().clone()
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
        let path = path(url);
        if path == "/auth/challenge" {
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
        if path.starts_with("/api/actions/") {
            return Ok(Answer {
                status: 401,
                body: r#"{"ok":false,"error":"challenge_required","detail":"this needs a one-use challenge from /auth/challenge"}"#.into(),
            });
        }
        self.store(method, url, body)
    }

    fn send_signed(&self, url: &str, body: &[u8], challenge: &str) -> Result<Answer, NoAnswer> {
        if matches!(*self.mode.lock().unwrap(), Mode::Silent) {
            return Err(NoAnswer);
        }
        let asked = self.challenges.lock().unwrap().remove(challenge);
        let body_text = String::from_utf8_lossy(body);
        if asked != Some((path(url), body_text.into_owned())) {
            return Ok(Answer {
                status: 401,
                body: r#"{"ok":false,"error":"challenge_required","detail":"the challenge is for another request"}"#.into(),
            });
        }
        self.store(Method::Json, url, body)
    }
}

impl Fake {
    /// `POST /auth/challenge`: one for the request described, or the passkey's options.
    fn challenge(&self, body: &[u8]) -> Answer {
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
        let body = if *self.assertion.lock().unwrap() {
            r#"{"publicKey":{},"assertion":true}"#.to_owned()
        } else {
            self.challenges
                .lock()
                .unwrap()
                .insert(id.clone(), (path, text));
            format!(r#"{{"id":"{id}","assertion":false}}"#)
        };
        Answer { status: 200, body }
    }

    /// A write that reached the console: recorded, and answered as every write is.
    fn store(&self, method: Method, url: &str, body: &[u8]) -> Result<Answer, NoAnswer> {
        let mut held = self.held.0.lock().unwrap();
        while *held {
            held = self.held.1.wait(held).unwrap();
        }
        drop(held);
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
        let (status, body) = self.writes.lock().unwrap().clone();
        Ok(Answer { status, body })
    }
}
