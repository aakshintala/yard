//! `GET /api/settings`.

pub(crate) const SETTINGS: &str = fixture!("settings.json");

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/settings").then_some(SETTINGS)
}
