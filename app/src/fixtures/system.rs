//! `GET /api/system`.

pub const SYSTEM: &str = fixture!("system.json");

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/system").then_some(SYSTEM)
}
