//! The console's Recent fixture, used by the fake.

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/recent").then_some(fixture!("recent.json"))
}
