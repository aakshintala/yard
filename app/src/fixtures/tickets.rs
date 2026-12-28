//! `GET /api/tickets`, its first closed page, and each ticket's `GET /api/tickets/{id}` and
//! `/sessions`. The open list's fixture holds the done rows too, so the closed page is empty,
//! also of one repository.

pub(crate) const TICKETS: &str = fixture!("tickets.json");

/// Each ticket fixture: its id, its detail and its sessions.
pub(crate) const DETAILS: &[(&str, &str, &str)] = &[
    (
        "t-33",
        fixture!("tickets/t-33.json"),
        fixture!("tickets/t-33/sessions.json"),
    ),
    (
        "t-35",
        fixture!("tickets/t-35.json"),
        fixture!("tickets/t-35/sessions.json"),
    ),
    (
        "t-36",
        fixture!("tickets/t-36.json"),
        fixture!("tickets/t-36/sessions.json"),
    ),
    (
        "t-38",
        fixture!("tickets/t-38.json"),
        fixture!("tickets/t-38/sessions.json"),
    ),
    (
        "t-39",
        fixture!("tickets/t-39.json"),
        fixture!("tickets/t-39/sessions.json"),
    ),
    (
        "t-40",
        fixture!("tickets/t-40.json"),
        fixture!("tickets/t-40/sessions.json"),
    ),
    (
        "t-41",
        fixture!("tickets/t-41.json"),
        fixture!("tickets/t-41/sessions.json"),
    ),
    (
        "t-42",
        fixture!("tickets/t-42.json"),
        fixture!("tickets/t-42/sessions.json"),
    ),
    (
        "t-44",
        fixture!("tickets/t-44.json"),
        fixture!("tickets/t-44/sessions.json"),
    ),
    (
        "t-47",
        fixture!("tickets/t-47.json"),
        fixture!("tickets/t-47/sessions.json"),
    ),
    (
        "t-49",
        fixture!("tickets/t-49.json"),
        fixture!("tickets/t-49/sessions.json"),
    ),
    (
        "t-51",
        fixture!("tickets/t-51.json"),
        fixture!("tickets/t-51/sessions.json"),
    ),
    (
        "t-52",
        fixture!("tickets/t-52.json"),
        fixture!("tickets/t-52/sessions.json"),
    ),
    (
        "t-55",
        fixture!("tickets/t-55.json"),
        fixture!("tickets/t-55/sessions.json"),
    ),
    (
        "t-56",
        fixture!("tickets/t-56.json"),
        fixture!("tickets/t-56/sessions.json"),
    ),
    (
        "t-57",
        fixture!("tickets/t-57.json"),
        fixture!("tickets/t-57/sessions.json"),
    ),
    (
        "t-58",
        fixture!("tickets/t-58.json"),
        fixture!("tickets/t-58/sessions.json"),
    ),
];

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    if path == "/api/tickets" {
        return Some(TICKETS);
    }
    let first = !path.contains("&before=");
    if path == "/api/tickets?state=closed"
        || (path.starts_with("/api/tickets?state=closed&repo=") && first)
    {
        return Some(r#"{"tickets": [], "next_before": null}"#);
    }
    let rest = path.strip_prefix("/api/tickets/")?;
    let (id, sessions) = match rest.strip_suffix("/sessions") {
        Some(id) => (id, true),
        None => (rest, false),
    };
    DETAILS
        .iter()
        .find(|(t, _, _)| *t == id)
        .map(|(_, detail, runs)| if sessions { *runs } else { *detail })
}
