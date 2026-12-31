//! A check that finds every build slot taken goes to a check machine.

use super::*;
use crate::service::check_machines::{self, tests::Rig};
use crate::values::runner::JobState;

const POLL: Duration = Duration::ZERO;

/// A free slot must cost nothing; a full host must not hold a slot, or a
/// queue place, for a check that runs elsewhere; and a head a machine gave no
/// pass must run here, or its ticket would wait for ever.
#[test]
fn a_check_goes_to_a_machine_only_when_every_slot_is_taken_and_its_next_runs_here() {
    for named in [false, true] {
        let rig = Rig::new(1);
        let mut remote = rig.remote();
        remote.test_report = Some("target/junit.xml");
        let (jobs, slots) = (Held::default(), BuildSlots::new(1));
        let mut gate = gate(&jobs, &slots, &rig.store, Duration::from_millis(1));
        gate.remote = Some(&remote);

        let (here, spec) = rig.check("one");
        rig.store.claim(spec.ticket, HOLDER, LEASE).unwrap();
        gate.start(&here, &spec).unwrap();
        assert_eq!(jobs.slots.lock().unwrap().len(), 1);
        assert!(rig.rental.commands().is_empty());
        assert_eq!(rig.rental.running().len(), 0);

        let (there, spec) = rig.check("two");
        rig.store.claim(spec.ticket, HOLDER, LEASE).unwrap();
        slots.carry_ticket_place(spec.ticket, Duration::from_secs(60));
        let handle = gate.start(&there, &spec).unwrap();
        assert_eq!(gate.wait_for(&handle, POLL).unwrap(), None);
        assert_eq!(jobs.slots.lock().unwrap().len(), 1);
        assert_eq!((slots.in_use(), slots.queued()), (1, 0));
        assert!(!slots.waiting_tickets().0.contains(&spec.ticket));
        assert!(slots.ticket_wait_age(spec.ticket).is_none());
        // A new conductor finds the run by its key.
        assert_eq!(gate.find(&there).unwrap(), Some(handle.clone()));

        let report = "<testsuite><testcase name=\"widgets::a\"><failure/></testcase></testsuite>";
        if named {
            rig.rental
                .set_file("/home/lane/checkout/target/junit.xml", report);
        }
        rig.rental
            .set_file("/opt/yard-check/check.log", "remote log");
        let (machine, process) = rig.start_of(&there);
        rig.rental
            .finish(&machine, process, 1, "# yard-check failed 1");
        assert_eq!(
            gate.wait_for(&handle, POLL).unwrap(),
            Some(JobState::Failed)
        );
        assert!(gate.recorded_lost(&handle));
        assert!(slots.ticket_wait_age(spec.ticket).is_none());
        let restarted = BuildSlots::new(1);
        check_machines::restore_wait(&rig.store, &restarted, &spec).unwrap();
        assert!(restarted.ticket_wait_age(spec.ticket).unwrap() >= Duration::from_secs(60));
        // Still full: the same head is not sent again, but waits here.
        assert!(gate.start("again", &spec).is_err());
        assert!(slots.ticket_wait_age(spec.ticket).unwrap() >= Duration::from_secs(60));
        assert!(slots.waiting_tickets().0.contains(&spec.ticket));
        jobs.end(&here);
        gate.wait(&JobHandle(here)).unwrap();
        gate.start("again", &spec).unwrap();
        assert_eq!(jobs.slots.lock().unwrap().last().unwrap().0, "again");
        if named {
            assert_eq!(
                *jobs.reruns.lock().unwrap(),
                [crate::ports::job_runner::CheckRerun {
                    log: "remote log".into(),
                    report: report.into(),
                }]
            );
        } else {
            assert!(jobs.reruns.lock().unwrap().is_empty());
        }
    }
}
