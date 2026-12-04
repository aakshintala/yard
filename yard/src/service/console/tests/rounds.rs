//! `GET /api/rounds` through a socket: the missing-part notes counted per
//! filer as the ticket stores it (`docs/design/descriptions.md`, section 3).

use serde_json::json;

use super::tickets::{append, at, json_of};
use super::*;
use crate::conductor::Event;
use crate::ports::job_runner::Description;
use crate::store::{NewTicket, TicketKind};
use crate::types::{JobId, TicketId};

fn filed(world: &World, by: &str, title: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: "example/repo".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: crate::types::Tier::Normal,
    };
    world.store.new_ticket_by(Some(by), &new).unwrap().id
}

fn passed(world: &World, id: TicketId, description: Description) {
    let asked = Event::QuestionsAsked {
        job: JobId(1),
        questions: Vec::new(),
        description,
        warning: None,
    };
    append(world, id, &[asked]);
}

#[test]
fn the_rounds_report_counts_missing_part_notes_per_filer_over_its_window() {
    let world = world("rounds-notes", Duration::from_secs(5));
    let old = filed(&world, "flywheel", "Old");
    passed(&world, old, Description::Problem);
    const DAY: i64 = 24 * 60 * 60 * 1000;
    at(&world, 1_000_000 + 8 * DAY);
    // `owner` is not a role: its note went to `unknown_filer`, and it is
    // counted under `owner`. `yardd` filed its ticket and got no note.
    for (by, description) in [
        ("surveyor", Description::Both),
        ("surveyor", Description::After),
        ("owner", Description::Problem),
        ("yardd", Description::Both),
        ("flywheel", Description::Ok),
    ] {
        let id = filed(&world, by, "New");
        passed(&world, id, description);
    }
    let merged = filed(&world, "flywheel", "Merged");
    // One fix round sent two findings the store has no cause for (each reads
    // as `implementation`), and one CI fix sent none: `implementation` is
    // one round of two, 50%, not 100%.
    for (name, payload) in [
        ("fix.done", json!({"findings": [901, 902]})),
        ("fix.done", json!({})),
        ("merge.done", json!({})),
    ] {
        world.store.append_event(merged, name, &payload).unwrap();
    }
    let one = json!([
        {"rounds": "0", "tickets": 0}, {"rounds": "1", "tickets": 0},
        {"rounds": "2", "tickets": 1}, {"rounds": "3", "tickets": 0},
        {"rounds": "4+", "tickets": 0},
    ]);
    assert_eq!(
        json_of(&world, "/api/rounds"),
        json!({
            "tickets": 1,
            "per_ticket": one,
            "by_cause": [{"cause": "implementation", "rounds": 1.0, "share": 50}],
            "description_notes": [
                {"filer": "surveyor", "notes": 2},
                {"filer": "owner", "notes": 1},
            ],
            "park_moves": [],
        })
    );
    // A wider window takes in the old ticket's note.
    assert_eq!(
        json_of(&world, "/api/rounds?days=30"),
        json!({
            "tickets": 1,
            "per_ticket": one,
            "by_cause": [{"cause": "implementation", "rounds": 1.0, "share": 50}],
            "description_notes": [
                {"filer": "surveyor", "notes": 2},
                {"filer": "flywheel", "notes": 1},
                {"filer": "owner", "notes": 1},
            ],
            "park_moves": [],
        })
    );
    for bad in ["days=0", "days=91", "days=x"] {
        let answer = get(world.addr, &format!("/api/rounds?{bad}"));
        assert_eq!(status(&answer), "400", "{bad}");
    }
}
