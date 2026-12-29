//! Placement-only pressure: parked work and role-visible machine-fault holds.
//! Lane admission and caps deliberately do not use these counts.

use super::*;

pub(super) fn fault_holds(
    store: &Store,
    config: &Config,
) -> Result<BTreeMap<String, String>, StoreError> {
    let holds = store.placement_faults(&config.service.host)?;
    for host in config.hosts.keys() {
        let name = format!("host:{host}:placement");
        if let Some(detail) = holds.get(host) {
            store.condition_open(&name, Some(detail))?;
            store.condition_alert(&name, 0, Some(detail))?;
        } else {
            store.condition_close(&name)?;
        }
    }
    Ok(holds)
}

/// Keep actual lane availability ahead of placement pressure, so even a
/// large parked backlog cannot make a free host lose to a full one.
fn rank(score: i64, parked: usize) -> (bool, i64) {
    if score >= 2 {
        (true, score - 2 * parked as i64)
    } else {
        (false, score)
    }
}

type Pick = Option<(i64, String)>;

/// Ignore a faulty host only when a healthy eligible host has room. Marks
/// and existing placements bypass the hold; kind-spared hosts stay separate.
pub(super) fn choose(
    choices: Vec<(i64, String, bool)>,
    holds: &BTreeMap<String, String>,
    bypass: bool,
    parked_on: &impl Fn(&str) -> usize,
) -> (Pick, Pick) {
    let avoid = !bypass
        && choices
            .iter()
            .any(|(score, host, _)| *score >= 2 && !holds.contains_key(host));
    let mut best = None;
    let mut spared = None;
    for (score, host, spare) in choices {
        if avoid && holds.contains_key(&host) {
            continue;
        }
        let pick = if spare { &mut spared } else { &mut best };
        if pick.as_ref().is_none_or(|(most, on): &(i64, String)| {
            rank(score, parked_on(&host)) > rank(*most, parked_on(on))
        }) {
            *pick = Some((score, host));
        }
    }
    (best, spared)
}
