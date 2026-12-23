//! The subject entries and the ask of one sweep's timed reminders.
use super::*;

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
