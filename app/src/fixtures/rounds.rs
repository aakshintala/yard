//! `GET /api/rounds`.

pub const ROUNDS: &str = fixture!("rounds.json");

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/rounds").then_some(ROUNDS)
}
