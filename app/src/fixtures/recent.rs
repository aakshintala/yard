//! The console's Recent fixture, shared by the fake and the web build.

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/recent").then_some(fixture!("recent.json"))
}
