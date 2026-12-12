//! `GET /api/settings`.

pub const SETTINGS: &str = fixture!("settings.json");

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/settings").then_some(SETTINGS)
}
