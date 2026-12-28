//! Picking a job's model from the configured list (`docs/design/models.md`).

use super::*;

/// Walk `list` and take the first entry the rules of `docs/design/models.md`
/// section 3 allow. The family rules: a review, behaviour or verify job never
/// runs on a family recorded on the ticket's build and fix jobs; a
/// plan-verify job never runs on a family recorded on its plan jobs (the
/// spec's `authors`) unless the list reaches its last entry, its fallback. Under
/// `prefer_different` (the spec's `family_preference`) those families bar
/// nothing: their entries are tried last. A fix job
/// takes the build's family when the list has an entry of it. An entry whose
/// `harness` the ticket is marked `not-harness:` for is passed over
/// (move.md section 9). The quota rules: an entry whose provider is out is
/// skipped (a job that fails on a limit marks its provider out, so its retry
/// takes another entry), as is one whose reading is `depleted` or under its
/// provider's `min_left`; of those left, an entry whose reading is known to
/// have room is taken before one with no reading, each in list order. Where
/// that entry has neighbours marked `equal`, the pace of their subscriptions
/// may move the pick to one of them ([`by_pace`]).
#[cfg(test)]
pub(crate) fn pick_from(list: &[Model], spec: &JobSpec) -> Pick {
    pick_with_fallback(list, spec, list.last().map(Model::name).as_deref())
}

/// [`pick_from`], the entry named `fallback` being the list's fallback: the
/// last entry of the list as configured, which a host's refusals do not move.
fn pick_with_fallback(list: &[Model], spec: &JobSpec, fallback: Option<&str>) -> Pick {
    let reviews = matches!(
        spec.kind,
        JobKind::Review | JobKind::Behaviour | JobKind::Verify | JobKind::PlanVerify
    );
    // A plan-verify job takes the planner's family only on the list's
    // fallback (`docs/design/models.md`, section 3).
    let family_barred = |entry: &Model| {
        reviews
            && spec.family_preference.is_none()
            && spec.authors.contains(&entry.family)
            && !(spec.kind == JobKind::PlanVerify && fallback == Some(entry.name().as_str()))
    };
    // Under `prefer_different`, how late a review tries an entry: a family
    // no job used, then a second review's first reviewers', then an author's.
    let rank = |entry: &Model| match &spec.family_preference {
        Some(_) if reviews && spec.authors.contains(&entry.family) => 2,
        Some(reviewed) if reviews && reviewed.contains(&entry.family) => 1,
        _ => 0,
    };
    let quota = &spec.quota;
    // Quota's own reason an entry may not run: its provider is out, or this
    // job already hit its limit on it.
    // A dispatch stop on this host bars the entry the same way.
    let quota_bar = |entry: &Model| {
        let name = entry.name();
        let pinned = quota.pin.as_ref().is_some_and(|pin| pin.model == name);
        if !pinned && quota.gave_up.as_ref() == Some(&name) {
            return Some(format!("{name} gave up on this ticket's build"));
        }
        quota.stopped.get(&name).cloned().or_else(|| {
            quota
                .bar(&entry.provider, entry.quota_key.as_deref())
                .cloned()
                .or_else(|| {
                    quota
                        .tried
                        .contains(&name)
                        .then(|| QuotaView::tried_why(&name))
                })
        })
    };
    // The build's family is a preference only while the list has an entry of
    // it that may run: with every one out, or passed over for its harness, a
    // fix takes another family (section 3).
    let builder = match spec.kind {
        JobKind::Fix => spec.builder.as_ref().filter(|family| {
            list.iter().any(|entry| {
                &entry.family == *family && !marked_off(entry, spec) && quota_bar(entry).is_none()
            })
        }),
        _ => None,
    };
    let listed: Vec<(String, String)> = list
        .iter()
        .map(|entry| (entry.model.clone(), entry.provider.clone()))
        .collect();
    let marked: Vec<String> = list
        .iter()
        .filter(|entry| marked_off(entry, spec))
        .map(Model::name)
        .collect();
    // Each entry and why it may not run; `None` for one that may.
    let barred: Vec<Option<String>> = list
        .iter()
        .map(|entry| match builder {
            _ if marked_off(entry, spec) => Some(format!(
                "{MARKED_OFF}{}",
                entry.harness.as_deref().unwrap_or_default()
            )),
            _ if family_barred(entry) => Some(family_why(&entry.family)),
            Some(family) if *family != entry.family => {
                Some(format!("not the build's family {family}"))
            }
            _ => quota_bar(entry),
        })
        .collect();
    let may = |i: &usize| barred[*i].is_none();
    let known = |i: &usize| quota.is_known(&list[*i].provider, list[*i].quota_key.as_deref());
    // The retry of a job that never reached a model stays on the entry that
    // job ran on, for any reason but its own rules: quota, read since, does
    // not move it (section 3).
    let same = quota.same.as_ref().and_then(|name| {
        let at = list.iter().position(|entry| entry.name() == *name)?;
        let rules = match builder {
            _ if marked_off(&list[at], spec) => false,
            _ if quota.stopped.contains_key(name) => false,
            _ if family_barred(&list[at]) => false,
            Some(family) => *family == list[at].family,
            None => true,
        };
        rules.then_some(at)
    });
    // The lane's session's model is taken ahead of the list's order while
    // it may run: quota and the ticket's marks bar it, the build's family
    // does not, since the session is the build's own or replaced it
    // (`docs/design/pipeline.md`, section 4).
    let continues = spec.lane.session_model.as_deref().map(model_id);
    let session = continues.and_then(|id| {
        list.iter().position(|entry| {
            entry.model == id && !marked_off(entry, spec) && quota_bar(entry).is_none()
        })
    });
    let mut paces = Vec::new();
    let chosen = same.or(session).or_else(|| {
        let first = (0..=2).find_map(|at| {
            let ranked = |i: &usize| may(i) && rank(&list[*i]) == at;
            (0..list.len())
                .filter(ranked)
                .find(known)
                .or_else(|| (0..list.len()).find(ranked))
        })?;
        // A plan-verify's fallback of the planner's family may run, but
        // only when the walk reaches it: no pace moves the pick there.
        let last_resort = |i: usize| {
            reviews && spec.family_preference.is_none() && spec.authors.contains(&list[i].family)
        };
        let may_move = |i: &usize| {
            may(i) && known(i) && rank(&list[*i]) == rank(&list[first]) && !last_resort(*i)
        };
        let (taken, compared) = by_pace(list, quota, first, may_move);
        paces = compared;
        Some(taken)
    });
    // The pace a compared entry was read at.
    let pace_of = |name: &str| {
        paces
            .iter()
            .find(|(of, _)| of == name)
            .map(|(_, pace)| *pace)
    };
    let skipped = list
        .iter()
        .zip(&barred)
        .enumerate()
        .take(chosen.unwrap_or(list.len()))
        .map(|(at, (entry, why))| {
            // An entry that may run, passed over for one of a family the
            // preference puts first.
            let later = chosen.is_some_and(|i| rank(entry) > rank(&list[i]));
            let why = match (&quota.same, same, why) {
                (Some(name), Some(_), _) => format!("the retry stays on {name}"),
                (_, _, Some(why)) => why.clone(),
                (..) if session.is_some() => format!(
                    "the lane's session runs on {}",
                    continues.unwrap_or_default()
                ),
                (..) if later && rank(entry) == 2 => family_why(&entry.family),
                (..) if later => format!("family {} ran a first review", entry.family),
                (..) if known(&at) => {
                    let taken = chosen.map(|i| list[i].name()).unwrap_or_default();
                    match (pace_of(&entry.name()), pace_of(&taken)) {
                        (Some(pace), Some(best)) => format!(
                            "its pace is {}: {taken}, its equal, has {}",
                            shown_pace(pace),
                            shown_pace(best)
                        ),
                        _ => format!("no pace to compare with {taken}, its equal"),
                    }
                }
                (..) => format!(
                    "no reading of {}: tried after an entry known to have room",
                    entry.provider
                ),
            };
            (entry.name(), why)
        })
        .collect();
    Pick {
        chosen: chosen.map(|i| JobModel {
            model: list[i].name(),
            family: list[i].family.clone(),
            provider: list[i].provider.clone(),
            harness: None,
        }),
        skipped,
        list: listed,
        marked,
        harness_gap: false,
        paces,
    }
}

/// How much higher, in hundredths, an equal's pace must be before a pick
/// leaves the first of the equals for it, so picks do not flip on every
/// reading.
const PACE_MARGIN: i64 = 10;

/// The entry to take in place of `first`, the one the walk found, and the
/// paces compared: of `first` and the entries marked equal to it that
/// `may_move` allows, the one with the highest pace, when that is over
/// [`PACE_MARGIN`] above `first`'s. The earlier of two alike is taken. An
/// entry with no pace is neither left nor taken for it (models.md,
/// section 3).
fn by_pace(
    list: &[Model],
    quota: &QuotaView,
    first: usize,
    may_move: impl Fn(&usize) -> bool,
) -> (usize, Vec<(String, i64)>) {
    let pace = |i: usize| quota.pace(&list[i].provider, list[i].quota_key.as_deref());
    let start = (0..=first).rev().find(|i| !list[*i].equal).unwrap_or(0);
    let after = list[start + 1..].iter().take_while(|entry| entry.equal);
    let compared: Vec<(usize, i64)> = (start..=start + after.count())
        .filter(|i| *i == first || may_move(i))
        .filter_map(|i| Some((i, pace(i)?)))
        .collect();
    let Some(own) = pace(first).filter(|_| compared.len() > 1) else {
        return (first, Vec::new());
    };
    let best = compared.iter().map(|(_, pace)| *pace).max().unwrap_or(own);
    let taken = match best > own + PACE_MARGIN {
        true => compared.iter().find(|(_, pace)| *pace == best),
        false => None,
    };
    (
        taken.map_or(first, |(i, _)| *i),
        compared
            .iter()
            .map(|(i, pace)| (list[*i].name(), *pace))
            .collect(),
    )
}

/// A pace in hundredths as a reader sees it: 93 is `0.93`.
fn shown_pace(pace: i64) -> String {
    format!("{}.{:02}", pace / 100, pace % 100)
}

/// The model id of an entry's name, `<model>[:<effort>]`, effort left out.
pub(crate) fn model_id(name: &str) -> &str {
    match name.rsplit_once(':') {
        Some((id, "low" | "medium" | "high" | "xhigh" | "max")) => id,
        _ => name,
    }
}

/// Why an entry of a family that wrote the change may not run a review,
/// behaviour or verify job.
pub(crate) fn family_why(family: &str) -> String {
    format!("family {family} wrote the change")
}

/// What a pick says of an entry passed over for its harness, before the
/// harness's name.
pub(crate) const MARKED_OFF: &str = "the ticket is marked not-harness:";

/// Whether the ticket's `not-harness:` marks pass `entry` over.
pub(super) fn marked_off(entry: &Model, spec: &JobSpec) -> bool {
    entry
        .harness
        .as_ref()
        .is_some_and(|harness| spec.not_harness.contains(harness))
}

/// [`pick_from`] over `list` on a host that refuses the harness `refuses`
/// names for an entry: such an entry is passed over, with that reason, and
/// the pick is a harness gap when no entry is chosen and the ticket's
/// `not-harness` marks pass over each entry the host leaves (D-164-1).
pub(crate) fn pick_refused(
    list: &[Model],
    spec: &JobSpec,
    refuses: impl Fn(&Model) -> Option<String>,
) -> Pick {
    let fallback = list.last().map(Model::name);
    pick_refused_with(list, spec, fallback, refuses)
}

/// [`pick_refused`] with the list's fallback named: the last entry of the
/// list as configured, which a role's pin (a one-entry `list`) does not move.
pub(crate) fn pick_refused_with(
    list: &[Model],
    spec: &JobSpec,
    fallback: Option<String>,
    refuses: impl Fn(&Model) -> Option<String>,
) -> Pick {
    // An entry kept is equal to the one kept before it only when every entry
    // between them is marked so: a refused first of the equals leaves the
    // next one first, not equal to what came before the group.
    let mut usable: Vec<Model> = Vec::new();
    let mut joined = true;
    for entry in list {
        joined &= entry.equal;
        if refuses(entry).is_none() {
            usable.push(Model {
                equal: joined,
                ..entry.clone()
            });
            joined = true;
        }
    }
    let mut pick = pick_with_fallback(&usable, spec, fallback.as_deref());
    pick.harness_gap = pick.chosen.is_none()
        && !list.is_empty()
        && usable.iter().all(|entry| marked_off(entry, spec));
    // Only an entry before the one chosen was passed over: a refused entry
    // after it is no fallback (models.md, section 3).
    let before = pick
        .chosen
        .as_ref()
        .and_then(|chosen| list.iter().position(|entry| entry.name() == chosen.model))
        .unwrap_or(list.len());
    for entry in &list[..before] {
        if let Some(name) = refuses(entry) {
            let why = format!("this host refuses harness {name}");
            pick.skipped.push((entry.name(), why));
        }
    }
    pick.list = list
        .iter()
        .map(|entry| (entry.model.clone(), entry.provider.clone()))
        .collect();
    pick.marked = list
        .iter()
        .filter(|entry| marked_off(entry, spec))
        .map(Model::name)
        .collect();
    pick
}

/// Why no entry of a step's list may run: each entry and the rule that
/// passed over it.
pub(crate) fn unusable(kind: JobKind, tier: Tier, skipped: &[(String, String)]) -> String {
    let entries: Vec<String> = skipped
        .iter()
        .map(|(model, why)| format!("{model} ({why})"))
        .collect();
    format!(
        "no entry of the {kind} list at tier {tier} is usable: {}",
        entries.join(", ")
    )
}

/// Keys name dirs, so only plain names are accepted.
pub(crate) fn check_key(key: &str) -> Result<(), PortError> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    match !key.is_empty() && key.chars().all(plain) {
        true => Ok(()),
        false => Err(failed(format!("not a usable job key: {key:?}"))),
    }
}
