//! The list a pick walks when a role pinned the step (`yard unpark
//! --model`, `docs/design/models.md` section 3; D-185-1).

use std::borrow::Cow;

use super::JobSpec;
use super::live::Model;
use crate::types::Tier;

/// The list `spec`'s job walks, and the spec it walks it with, from
/// `lists`, the step's list at each tier. With a pin whose entry is on any
/// tier's list, that entry alone, so a provider out makes the job wait on
/// quota rather than take another entry; a limit this job hit on it does
/// not bar it, so the job restarts there once its provider has room.
/// Otherwise the list of the job's tier, as it is. `None` when the step
/// has no list at that tier.
pub fn walked<'a>(
    spec: &'a JobSpec,
    lists: impl Fn(Tier) -> Option<&'a [Model]>,
) -> Option<(Cow<'a, [Model]>, Cow<'a, JobSpec>)> {
    let list = lists(spec.tier)?;
    let pinned = spec.quota.pin.as_ref().and_then(|pin| {
        Tier::ALL
            .into_iter()
            .filter_map(&lists)
            .flatten()
            .find(|entry| entry.name() == pin.model)
    });
    let Some(entry) = pinned else {
        return Some((Cow::Borrowed(list), Cow::Borrowed(spec)));
    };
    let mut spec = spec.clone();
    spec.quota.tried.clear();
    Some((Cow::Owned(vec![entry.clone()]), Cow::Owned(spec)))
}
