//! The ticket page's lines for an overlap wait and its end
//! (conductor-holes.md section 4, "Overlap waits for the ticket ahead").

use std::time::Duration;

use super::tickets::{append, json_of, ticket, to_ci};
use super::*;
use crate::conductor::{Event, OverlapDone};

#[test]
fn the_ticket_page_shows_an_overlap_wait_and_why_it_ended() {
    let world = world("tickets-overlap", Duration::from_secs(5));
    let ahead = ticket(&world, "example/yard", "Ahead", "", None);
    let behind = ticket(&world, "example/yard", "Behind", "", None);
    to_ci(&world, behind, 7);
    append(
        &world,
        behind,
        &[
            Event::MergeOverlapWait {
                behind: ahead,
                files: vec!["src/widget.rs".to_string(), "src/other.rs".to_string()],
            },
            Event::MergeOverlapDone {
                reason: OverlapDone::Timeout,
            },
        ],
    );

    let one = json_of(&world, &format!("/api/tickets/{behind}"));
    let texts: Vec<String> = one["phases"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|phase| phase["steps"].as_array().unwrap().clone())
        .map(|step| step["text"].as_str().unwrap().to_string())
        .collect();
    assert!(
        texts.contains(&format!(
            "Merging main conflicts with {ahead}: waits for it (2 files)"
        )),
        "{texts:?}"
    );
    assert!(
        texts.contains(&"Overlap wait ended: timeout".to_string()),
        "{texts:?}"
    );
}
