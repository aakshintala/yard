//! `GET /api/needs-you`.

pub const NEEDS_YOU: &str = fixture!("needs-you.json");

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/needs-you").then_some(NEEDS_YOU)
}
