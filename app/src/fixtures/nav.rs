//! `GET /api/nav`.

pub(crate) const NAV: &str = fixture!("nav.json");

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/nav").then_some(NAV)
}
