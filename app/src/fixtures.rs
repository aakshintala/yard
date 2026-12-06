//! The console's own fixtures, and a fake console that serves them.

use std::sync::Mutex;

use crate::client::{Answer, Fetch, NoAnswer};

macro_rules! fixture {
    ($path:literal) => {
        include_str!(concat!("../../yard/console/fixtures/", $path))
    };
}

pub const NAV: &str = fixture!("nav.json");

pub const THREADS: &[(u64, &str)] = &[
    (1, fixture!("threads/1.json")),
    (10, fixture!("threads/10.json")),
    (30, fixture!("threads/30.json")),
    (50, fixture!("threads/50.json")),
    (55, fixture!("threads/55.json")),
    (58, fixture!("threads/58.json")),
    (60, fixture!("threads/60.json")),
    (70, fixture!("threads/70.json")),
    (75, fixture!("threads/75.json")),
    (80, fixture!("threads/80.json")),
    (85, fixture!("threads/85.json")),
    (90, fixture!("threads/90.json")),
];

enum Mode {
    /// Serves the fixtures by path, and 404 for anything else.
    Console,
    /// Never answers.
    Silent,
    /// Gives the same answer to everything.
    Answering(u16, String),
}

/// A console in memory. It records every URL asked for.
pub struct Fake {
    mode: Mutex<Mode>,
    asked: Mutex<Vec<String>>,
}

impl Fake {
    fn new(mode: Mode) -> Fake {
        Fake {
            mode: Mutex::new(mode),
            asked: Mutex::new(Vec::new()),
        }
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

    /// From now on, serve the fixtures.
    pub fn come_back(&self) {
        *self.mode.lock().unwrap() = Mode::Console;
    }

    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl Fetch for Fake {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.asked.lock().unwrap().push(url.to_owned());
        let path = url
            .splitn(4, '/')
            .nth(3)
            .map(|p| format!("/{p}"))
            .unwrap_or_default();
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
            Mode::Console if path == "/api/nav" => ok(NAV),
            Mode::Console => {
                let id = path
                    .strip_prefix("/api/topics/")
                    .and_then(|id| id.parse::<u64>().ok());
                match THREADS.iter().find(|(t, _)| Some(*t) == id) {
                    Some((_, body)) => ok(body),
                    None => Ok(Answer {
                        status: 404,
                        body: "{\"error\":\"not_found\"}".into(),
                    }),
                }
            }
        }
    }
}
