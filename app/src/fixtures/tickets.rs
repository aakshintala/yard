//! `GET /api/tickets`.

pub const TICKETS: &str = fixture!("tickets.json");

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/tickets").then_some(TICKETS)
}
