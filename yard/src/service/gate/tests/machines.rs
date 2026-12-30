//! A check that finds every build slot taken goes to a check machine.

use super::*;
use crate::service::check_machines::tests::Rig;
use crate::values::runner::JobState;

const POLL: Duration = Duration::ZERO;

/// A free slot must cost nothing; a full host must not hold a slot, or a
/// queue place, for a check that runs elsewhere; and a head a machine gave no
/// pass must run here, or its ticket would wait for ever.
#[test]
fn a_check_goes_to_a_machine_only_when_every_slot_is_taken_and_its_next_runs_here() {
    let rig = Rig::new(1);
    let remote = rig.remote();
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
    let handle = gate.start(&there, &spec).unwrap();
    assert_eq!(gate.wait_for(&handle, POLL).unwrap(), None);
    assert_eq!(jobs.slots.lock().unwrap().len(), 1);
    assert_eq!((slots.in_use(), slots.queued()), (1, 0));
    // A new conductor finds the run by its key.
    assert_eq!(gate.find(&there).unwrap(), Some(handle.clone()));

    assert_eq!(
        rig.end(&there, 1, "# yard-check failed 1"),
        JobState::Failed
    );
    assert!(gate.recorded_lost(&handle));
    // Still full: the same head is not sent again, but waits here.
    assert!(gate.start("again", &spec).is_err());
    jobs.end(&here);
    gate.wait(&JobHandle(here)).unwrap();
    gate.start("again", &spec).unwrap();
    assert_eq!(jobs.slots.lock().unwrap().last().unwrap().0, "again");
}
