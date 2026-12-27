//! The console's own fixtures, one file per read under `src/fixtures/`. Compiled for tests, with
//! the fake console that serves them (`fixtures/fake.rs`), and for the web build, which answers
//! its reads from them (`src/sample.rs`); no Mac, iPhone or Linux binary holds one.
//! `reads!` lists the reads served.

// The web build serves the reads and names none of their bodies.
#![cfg_attr(not(test), allow(dead_code))]

#[cfg(test)]
mod fake;
#[cfg(test)]
pub(crate) use fake::{Fake, Passkeys};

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
    inbox,
    nav,
    needs_you,
    push,
    recent,
    reports,
    roles,
    rounds,
    search,
    sessions,
    settings,
    shelf,
    system,
    thread,
    tickets,
    topics,
}

/// The body the console gives for `path`, with its query; `None` when no fixture holds it.
pub(crate) fn serve(path: &str) -> Option<&'static str> {
    SERVES.iter().find_map(|serve| serve(path))
}

/// The path of `url`, with its query.
pub(crate) fn path(url: &str) -> String {
    url.splitn(4, '/')
        .nth(3)
        .map(|p| format!("/{p}"))
        .unwrap_or_default()
}
