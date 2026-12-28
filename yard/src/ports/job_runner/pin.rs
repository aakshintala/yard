//! The list a pick walks when a role pinned the step (`yard unpark
//! --model`, `docs/design/models.md` section 3; D-185-1).

use std::borrow::Cow;

use super::JobSpec;
use super::live::Model;
use crate::types::Tier;

/// The list `spec`'s job walks, and the spec it walks it with, from
/// `lists`, the step's list at each tier. With a pin whose entry is on any
/// tier's list, that entry alone, so a provider out makes the job wait on
/// quota rather than take another entry. A limit this job's chain already
/// hit on it bars it for the pass, as for any entry: the pass waits and the
/// next one starts there again once its provider has room. With a pin whose
/// entry no tier's list holds now (config was reloaded), an empty list: no
/// entry may run, and nothing else takes its place. With no pin, the list
/// of the job's tier, as it is. `None` when the step has no list at that
/// tier.
pub(crate) fn walked<'a>(
    spec: &'a JobSpec,
    lists: impl Fn(Tier) -> Option<&'a [Model]>,
) -> Option<(Cow<'a, [Model]>, Cow<'a, JobSpec>)> {
    let list = lists(spec.tier)?;
    let Some(pin) = spec.quota.pin.as_ref() else {
        return Some((Cow::Borrowed(list), Cow::Borrowed(spec)));
    };
    let pinned = Tier::ALL
        .into_iter()
        .filter_map(&lists)
        .flatten()
        .find(|entry| entry.name() == pin.model)
        .cloned();
    Some((
        Cow::Owned(pinned.into_iter().collect()),
        Cow::Borrowed(spec),
    ))
}
