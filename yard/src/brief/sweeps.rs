//! The subject entries and the ask of one part of the shared role sweep: its
//! reminders and alerts, each as its own kind's sweep lists it.
use super::*;
use crate::store::SweepItem;

pub(super) fn lead(store: &Store, batch: i64) -> Result<String, BriefError> {
    let handed = match store.handed_why(batch)? {
        Some(why) => format!(
            "A run on a cheaper model handed these up: {}\n",
            plain(&why)
        ),
        None => String::new(),
    };
    Ok(format!(
        "Reminders and alerts waiting for you, sweep batch {batch}.\n{handed}\n"
    ))
}

/// The open members of part `batch` that its subject has no room to list
/// whole, in order: they get a further part. The first is always listed, cut
/// when it is larger than the budget alone.
pub(crate) fn sweep_over(
    store: &Store,
    role: &Role,
    batch: i64,
) -> Result<Vec<SweepItem>, BriefError> {
    let mut used = heading("Subject").len() + lead(store, batch)?.len();
    let mut kept = 0;
    let items = store.current_sweep_items(batch)?;
    for item in &items {
        used += entry(store, item)?.len();
        if kept > 0 && used >= role.subject_max_bytes {
            break;
        }
        kept += 1;
    }
    Ok(items.into_iter().skip(kept).collect())
}

pub(super) fn entries(store: &Store, batch: i64) -> Result<Vec<String>, BriefError> {
    store
        .current_sweep_items(batch)?
        .iter()
        .map(|item| entry(store, item))
        .collect()
}

fn entry(store: &Store, item: &SweepItem) -> Result<String, BriefError> {
    match item {
        SweepItem::Reminder(one) => {
            let mut text = reminders::entry(store, one)?;
            // An event reminder shows what it waited for.
            if one.fire_at.is_none()
                && !one.repeat
                && let Some(post) = one.fired_post
            {
                text += &matched(store, post)?;
            }
            Ok(text)
        }
        SweepItem::Fire(post, one) => Ok(reminders::entry(store, one)? + &matched(store, *post)?),
        SweepItem::Alert(post) => alerts::entry(store, *post),
    }
}

fn matched(store: &Store, post: i64) -> Result<String, BriefError> {
    let due = store.post(post)?;
    let rest = due_match(&due.body, due.detail.as_deref().unwrap_or_default());
    Ok(format!(
        "What matched, P-{post}:\n{}\n",
        plain(rest.trim_end())
    ))
}

pub(super) const ASK: &str = "Handle each listed item on its own, and write what you decided about a ticket on that ticket. A reminder: do what it asks, then `yard commitment done C-<n>`, or `yard commitment drop C-<n> --why <reason>` when it no longer applies; a repeating one stays open, so drop it only to end it. An alert: act on it in its own thread with `yard post --reply-to <alert post id>`; only that reply answers it. A reply does not resolve it: once its cause ends, run `yard resolve <alert post id> --by <role>` on one a role resolves. Stop after the listed items. Told you are on a cheaper model, `yard activation hand-up --only C-<n>` or `P-<n>` (an alert, or one match of a repeating reminder) with `--why <s>` hands up that item alone; do the rest. One left open comes back with a later sweep, at most once after a clean run.";
