//! `GET /api/rounds`.

pub(crate) const ROUNDS: &str = fixture!("rounds.json");

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/rounds").then_some(ROUNDS)
}
