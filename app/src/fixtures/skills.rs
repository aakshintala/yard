//! The console's skills pack index fixture.

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/skills").then_some(fixture!("skills.json"))
}
