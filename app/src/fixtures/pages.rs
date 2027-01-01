//! The console's live pages, used by the fake.

pub fn serve(path: &str) -> Option<&'static str> {
    Some(match path {
        "/api/pages" => fixture!("pages.json"),
        "/api/pages/cost" => fixture!("pages/cost.json"),
        "/api/pages/old-counts" => fixture!("pages/old-counts.json"),
        _ => return None,
    })
}
