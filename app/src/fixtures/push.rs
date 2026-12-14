//! `GET /api/push`.

pub const PUSH: &str = fixture!("push.json");

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/push").then_some(PUSH)
}
