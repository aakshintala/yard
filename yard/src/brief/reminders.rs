//! The subject entries and the ask of one sweep's timed reminders.
use super::*;

pub(super) fn lead(batch: i64) -> String {
    format!("Timed reminders due, sweep batch {batch}.\n\n")
}

/// The members of `batch` that its subject has no room to list whole, in
/// order: a run lists the others. The first is always listed, cut when it is
/// larger than the budget alone.
pub fn reminders_over(store: &Store, role: &Role, batch: i64) -> Result<Vec<i64>, BriefError> {
    let mut used = heading("Subject").len() + lead(batch).len();
    let mut kept = 0;
    let entries = entries(store, batch)?;
    for entry in &entries {
        used += entry.len();
        if kept > 0 && used >= role.subject_max_bytes {
            break;
        }
        kept += 1;
    }
    let members = store.current_reminders(batch)?;
    Ok(members.iter().skip(kept).map(|one| one.id).collect())
}

pub(super) fn entries(store: &Store, batch: i64) -> Result<Vec<String>, BriefError> {
    Ok(store
        .current_reminders(batch)?
        .into_iter()
        .map(|one| {
            let repeating = match one.repeat {
                true => " (repeating)",
                false => "",
            };
            format!(
                "{}{repeating} when {}: {}\n\n",
                one.name(),
                one.trigger,
                plain(one.text.trim_end())
            )
        })
        .collect())
}

pub(super) const ASK: &str = "Do what each listed reminder asks, then close it: `yard commitment done C-<n>`, or `yard commitment drop C-<n> --why <reason>` when it no longer applies. A repeating one stays open and `yard commitment done` is refused: drop it only to end it. Stop after the listed ones. One left open comes back with a later sweep, at most once after a clean run.";
