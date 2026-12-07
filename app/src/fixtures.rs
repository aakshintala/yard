//! The console's own fixtures, one file per read under `src/fixtures/`, and a fake console that
//! serves them.

use std::sync::Mutex;

use crate::client::{Answer, Fetch, NoAnswer};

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
    nav,
    needs_you,
    system,
    thread,
}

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
            Mode::Console => match SERVES.iter().find_map(|serve| serve(&path)) {
                Some(body) => ok(body),
                None => Ok(Answer {
                    status: 404,
                    body: "{\"error\":\"not_found\"}".into(),
                }),
            },
        }
    }
}
