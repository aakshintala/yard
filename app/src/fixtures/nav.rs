//! `GET /api/nav`.

pub const NAV: &str = fixture!("nav.json");

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/nav").then_some(NAV)
}
