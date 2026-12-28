//! A ticket waiting at merge on a merge hold or an overlapping ticket gives
//! up its lane, and takes the next one ahead of new work when the wait ends
//! (worker.md section 6a).

use serde_json::json;

use super::wait_rows::{Rig, job_cap, rig_with};
use super::*;
use crate::ports::job_runner::{JobKind, JobState};

fn wait(on: Wait) -> Outcome {
    Outcome::Wait {
        step: Step::Merge,
        on,
    }
}

fn lanes(rig: &Rig) -> (Vec<TicketId>, Vec<TicketId>) {
    let host = &rig.config.service.host;
    let lanes = host_lanes(&rig.store, &rig.config, &rig.shared, host).unwrap();
    (lanes.taking, lanes.at_merge)
}

#[test]
fn a_held_or_overlapping_ticket_frees_its_lane_and_resumes_before_new_work() {
    for overlap in [false, true] {
        let mut rig = rig_with(&format!("merge-released-{overlap}"), 2, |_| {});
        let ahead = rig.filler("ahead");
        let id = ticket(&rig.store, "a", &[]).id;
        let on = if overlap {
            rig.store
                .append_event(
                    id,
                    "merge.overlap_wait",
                    &json!({"behind": ahead.to_string(), "files": ["src/x"]}),
                )
                .unwrap();
            Wait::Overlap("waits".into())
        } else {
            rig.store
                .set_merge_hold(id, true, "admin", Some("ship order"))
                .unwrap();
            Wait::MergeHeld("held".into())
        };
        rig.script(id, vec![wait(on); 9]);
        rig.tick();
        assert_eq!(lanes(&rig), (vec![ahead], vec![id]));

        let next = ticket(&rig.store, "next", &[]).id;
        rig.script(next, vec![job_cap(); 9]);
        rig.tick();
        assert_eq!(lanes(&rig), (vec![ahead, next], vec![id]));

        // A restart of yardd changes nothing.
        rig.store.start_yardd_run().unwrap();
        rig.shared = Arc::new(Shared::new(1));
        rig.tick();
        assert_eq!(lanes(&rig), (vec![ahead, next], vec![id]));

        // The wait ends as one lane frees: the ticket takes it, not the
        // ticket that has not started.
        let new = ticket(&rig.store, "new", &[]).id;
        if overlap {
            let ended = json!({"reason": "timeout"});
            rig.store
                .append_event(id, "merge.overlap_done", &ended)
                .unwrap();
        } else {
            rig.store.set_merge_hold(id, false, "admin", None).unwrap();
        }
        // A pass under way reads the wait ended before the tick does: it
        // does not take a lane past the cap, before or after the tick's own
        // note of it.
        for _ in 0..2 {
            assert!(!take_lane_back(&rig.store, &rig.config, &rig.shared, id).unwrap());
            assert_eq!(lanes(&rig), (vec![ahead, next], vec![]));
        }
        rig.free(ahead);
        rig.script(id, vec![job_cap(); 9]);
        rig.advance(120);
        rig.tick();
        assert_eq!(lanes(&rig), (vec![id, next], vec![]), "overlap {overlap}");
        assert!(!rig.store.is_claimed(new).unwrap());
    }
}

#[test]
fn a_held_ticket_whose_work_is_not_saved_keeps_its_lane() {
    let mut rig = rig_with("merge-released-unsaved", 1, |_| {});
    let id = ticket(&rig.store, "a", &[]).id;
    rig.store
        .set_merge_hold(id, true, "admin", Some("ship order"))
        .unwrap();
    // An earlier job's work was saved; the last one ended and nothing saved
    // its work, as when yardd stops between the two.
    let host = rig.config.service.host.clone();
    let run = rig.store.start_run(id, &host).unwrap();
    let [first, last] = [(); 2].map(|()| {
        let job = rig.store.new_job(run, id, JobKind::Build).unwrap();
        rig.store
            .finish_job(job.id, JobState::Succeeded, "log", None)
            .unwrap();
        job.id.0
    });
    rig.store.end_run(run, "wait").unwrap();
    let saved = |job| json!({"commit": "abc123", "after_job": job});
    rig.store
        .append_event(id, "wip.saved", &saved(first))
        .unwrap();
    rig.script(id, vec![wait(Wait::MergeHeld("held".into())); 9]);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![id], vec![]));
    let open = rig.store.open_wait(id).unwrap().unwrap();
    assert_eq!(
        open.detail.as_deref(),
        Some("held; keeps its lane: its work is not saved")
    );

    rig.store
        .append_event(id, "wip.saved", &saved(last))
        .unwrap();
    rig.advance(120);
    rig.tick();
    assert_eq!(lanes(&rig), (vec![], vec![id]));
}
