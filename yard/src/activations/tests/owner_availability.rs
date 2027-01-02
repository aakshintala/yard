//! Owner availability stays outside the cached and cut parts of role prompts.

use super::*;

#[test]
fn first_and_resumed_prompts_carry_the_live_line_without_changing_fixed_bytes() {
    let mut h = harness("");
    h.jobs.resumable();
    // Shrink the dynamic budget without touching the fixed charter.
    h.config
        .roles
        .as_mut()
        .unwrap()
        .get_mut(ROLE)
        .unwrap()
        .factory_max_bytes = 64;
    let ticket = ticket(&h.store, "one", &[]).id;
    let id = h.settled_park(ticket);
    let first = h.fresh(id);
    assert!(first.text().contains("Owner: available."));
    assert!(!first.text().contains("last posted or answered"));
    h.post("owner", "surveyor", PostKind::Post, None);
    h.clock.advance(Duration::from_secs(60));
    h.store.set_owner_availability(false).unwrap();
    let away = h.fresh(id);
    let text = away.text();
    let line = "Owner: away since 1969-12-31 16:01 PST; last posted or answered 1969-12-31 16:00 PST. Away is not approval; anything needing the owner's yes still waits.";
    assert!(text.contains(&format!("{line}\n\n## The ask")), "{text}");
    assert_eq!(
        &first.text()[..first.stable_bytes],
        &text[..away.stable_bytes]
    );
    let resumed = h.resumed_park(ticket);
    assert!(
        resumed.contains(&format!("{line}\n\n## The ask")),
        "{resumed}"
    );
}
