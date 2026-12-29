//! `GET /api/works/{slug}/shelf`, `GET /api/general/shelf` and `GET /api/direct/{role}/shelf`. The
//! console keeps no fixture of a shelf, so these are the app's own, in the console's shape:
//! identities' shelf holds a pinned link, two tickets and the files thread 10 put there; design's
//! Direct shelf holds a pinned link and a file; every other shelf is empty.

/// identities' shelf: a pinned link, the running t-44 and the done t-42, and thread 10's files,
/// newest first.
pub(crate) const IDENTITIES: &str = r#"{
  "pinned": [
    {"id": 7, "kind": "link", "ref": "https://example.com/passkeys/rollout", "title": "Passkey rollout checklist",
     "by": "owner", "at": 1796200000000, "topic": null, "pinned_by": "owner", "pinned_at": 1796200060000}
  ],
  "tickets": [
    {"id": 5, "kind": "ticket", "ref": "t-44", "title": "Replay a Mac lane's events after a network break",
     "by": "owner", "at": 1796211000000, "topic": 10, "pinned_by": null, "pinned_at": null,
     "state": "running", "lane": "mac"},
    {"id": 6, "kind": "ticket", "ref": "t-42", "title": "Lane hosts connect out to yardd for launch orders",
     "by": "planner", "at": 1796205000000, "topic": null, "pinned_by": null, "pinned_at": null,
     "state": "done", "lane": null}
  ],
  "items": [
    {"id": 4, "kind": "file", "ref": "2", "title": "timeline.html", "by": "owner", "at": 1796210460000,
     "topic": 10, "pinned_by": null, "pinned_at": null},
    {"id": 3, "kind": "file", "ref": "4", "title": "rollout-plan.pdf", "by": "design", "at": 1796210040000,
     "topic": 10, "pinned_by": null, "pinned_at": null},
    {"id": 2, "kind": "file", "ref": "3", "title": "front-door.png", "by": "design", "at": 1796210040000,
     "topic": 10, "pinned_by": null, "pinned_at": null},
    {"id": 1, "kind": "file", "ref": "1", "title": "queue-depth.png", "by": "design", "at": 1796210040000,
     "topic": 10, "pinned_by": null, "pinned_at": null}
  ]
}"#;

/// design's Direct shelf: a pinned link and a file it sent there.
pub(crate) const DESIGN: &str = r#"{
  "pinned": [
    {"id": 21, "kind": "link", "ref": "https://example.com/design/tokens", "title": "Design tokens",
     "by": "owner", "at": 1796200000000, "topic": null, "pinned_by": "owner", "pinned_at": 1796200060000}
  ],
  "tickets": [],
  "items": [
    {"id": 22, "kind": "file", "ref": "3", "title": "front-door.png", "by": "design", "at": 1796210040000,
     "topic": 10, "pinned_by": null, "pinned_at": null,
     "file": {"name": "front-door.png", "kind": "png", "size": 40, "width": 32, "height": 24,
       "removed": false, "missing": false}}
  ]
}"#;

/// An empty shelf.
pub(crate) const EMPTY: &str = r#"{"pinned": [], "tickets": [], "items": []}"#;

pub(crate) fn serve(path: &str) -> Option<&'static str> {
    match path {
        "/api/works/identities/shelf" => Some(IDENTITIES),
        "/api/general/shelf" => Some(EMPTY),
        "/api/direct/design/shelf" => Some(DESIGN),
        p if p.starts_with("/api/works/") && p.ends_with("/shelf") => Some(EMPTY),
        p if p.starts_with("/api/direct/") && p.ends_with("/shelf") => Some(EMPTY),
        _ => None,
    }
}
