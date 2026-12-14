//! `GET /api/system`.

pub const SYSTEM: &str = fixture!("system.json");
/// A host away and past its guards, a red main, a failed backup and a silent role.
pub const TROUBLE: &str = fixture!("system-trouble.json");
/// Nothing wrong: both hosts connected, a good backup, no trouble.
pub const QUIET: &str = fixture!("system-quiet.json");
/// Paused by the owner, with a reason.
pub const PAUSED: &str = fixture!("system-paused.json");
/// Fuel running low on two subscriptions.
pub const QUOTA: &str = fixture!("system-quota.json");

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/system").then_some(SYSTEM)
}
