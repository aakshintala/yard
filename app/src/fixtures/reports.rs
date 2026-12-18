//! `GET /api/reports?range=`, `GET /api/reports/standing` and its `?repo=`.

pub const WEEK: &str = fixture!("reports/week.json");
pub const DAYS_30: &str = fixture!("reports/30d.json");
pub const DAYS_90: &str = fixture!("reports/90d.json");
pub const STANDING: &str = fixture!("reports/standing.json");
pub const YARD: &str = fixture!("reports/standing-yard.json");
pub const FIBER: &str = fixture!("reports/standing-fiber.json");

pub fn serve(path: &str) -> Option<&'static str> {
    match path {
        "/api/reports?range=week" => Some(WEEK),
        "/api/reports?range=30d" => Some(DAYS_30),
        "/api/reports?range=90d" => Some(DAYS_90),
        "/api/reports/standing" => Some(STANDING),
        "/api/reports/standing?repo=example%2Fyard" => Some(YARD),
        "/api/reports/standing?repo=example%2Ffiber" => Some(FIBER),
        _ => None,
    }
}
