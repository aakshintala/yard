//! The console's own fixtures and fake console, compiled only for tests.
//! `reads!` lists the reads served.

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

// Each read's module is declared here as a plain item, not by the macro below: `cargo fmt`
// does not follow a module that a macro declares, so its file would escape the format check.
pub mod availability;
pub mod direct;
pub mod inbox;
pub mod nav;
pub mod needs_you;
pub mod pages;
pub mod push;
pub mod recent;
pub mod reports;
pub mod roles;
pub mod rounds;
pub mod search;
pub mod sessions;
pub mod settings;
pub mod shelf;
pub mod skills;
pub mod system;
pub mod thread;
pub mod tickets;
pub mod topics;

/// The list of reads. Each `src/fixtures/<read>.rs` holds its fixtures and
/// `pub fn serve(path: &str) -> Option<&'static str>`, the body the console gives for `path`.
/// A new read adds two lines: `pub mod <read>;` above, and `<read>,` here.
macro_rules! reads {
    ($($read:ident),* $(,)?) => {
        const SERVES: &[fn(&str) -> Option<&'static str>] = &[$($read::serve),*];
    };
}

reads! {
    availability,
    direct,
    inbox,
    nav,
    needs_you,
    pages,
    push,
    recent,
    reports,
    roles,
    rounds,
    search,
    sessions,
    settings,
    shelf,
    skills,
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
