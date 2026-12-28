//! `GET /api/search`. The fixture answers every query; a test serves its own answer by path.

pub(crate) const SEARCH: &str = fixture!("search.json");

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    path.starts_with("/api/search?").then_some(SEARCH)
}
