//! `GET /api/sessions/{run}/events` and `GET /api/sessions/search`. Each run's fixture answers
//! with or without `after`; the search fixture answers every query. A test serves its own answer
//! by path.

pub(crate) const SEARCH: &str = fixture!("sessions/search.json");

/// Each run fixture: its number and its events.
pub(crate) const RUNS: &[(&str, &str)] = &[
    ("9", fixture!("sessions/9/events.json")),
    ("12", fixture!("sessions/12/events.json")),
    ("14", fixture!("sessions/14/events.json")),
];

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    let rest = path.strip_prefix("/api/sessions/")?;
    if rest.starts_with("search?") {
        return Some(SEARCH);
    }
    let run = rest.split('?').next()?.strip_suffix("/events")?;
    RUNS.iter().find(|(r, _)| *r == run).map(|(_, body)| *body)
}
