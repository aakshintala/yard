//! `GET /api/inbox`, in the shape console-api.md gives it (Read endpoints, Inbox). The console's
//! own fixture comes with its read (t-485); until then the app's tests keep this one.

pub const INBOX: &str = r##"{
  "needs": [],
  "unread": [
    {
      "id": 50,
      "kind": "thread",
      "title": "Socket test fails on the box only",
      "place": "#console",
      "work": "console",
      "last_at": 1796219000000,
      "root_text": "The socket test passes on the Mac and fails on the box every time, at the second connect. It looks like the box's socket directory is not cleaned between runs, so the second bind finds the first one's file.",
      "last": {"by": "surveyor", "line": "Found it: the runner keeps /run between jobs."}
    },
    {
      "id": 30,
      "kind": "thread",
      "title": "Moving the merge queue to the box",
      "place": "General",
      "work": null,
      "last_at": 1796218000000,
      "root_text": "Moving the merge queue to the box.",
      "last": {"by": "switchyard", "line": "The queue runs on the box from tonight."}
    },
    {
      "id": 10,
      "kind": "thread",
      "title": "Touch ID on every answer",
      "place": "Flywheel",
      "work": null,
      "last_at": 1796217000000,
      "root_text": "Should every answer ask for Touch ID?",
      "last": {"by": "owner", "line": "Only for the signed writes."}
    },
    {
      "id": 80,
      "kind": "note",
      "title": "The standing topic between the owner and design (roles.md section 10): the owner's notes",
      "place": "General",
      "work": null,
      "last_at": 1796216000000,
      "last_id": 86,
      "root_text": "The standing topic between the owner and design (roles.md section 10): the owner's notes to design with no ticket land here, and a matter that grows gets a topic of its own.",
      "direct_role": "design",
      "direct_thread": null,
      "last": {"by": "design", "line": "Filed t-1166: the Inbox row."}
    }
  ]
}"##;

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/inbox").then_some(INBOX)
}
