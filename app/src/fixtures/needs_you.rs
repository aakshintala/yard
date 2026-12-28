//! `GET /api/needs-you`.

pub(crate) const NEEDS_YOU: &str = fixture!("needs-you.json");

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/needs-you").then_some(NEEDS_YOU)
}
