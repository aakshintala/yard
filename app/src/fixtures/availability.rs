//! Owner availability fixture.

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/owner-availability").then_some(fixture!("owner-availability.json"))
}
