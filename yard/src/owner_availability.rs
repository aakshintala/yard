//! The owner's availability line shared by role prompts and `yard status`.

use crate::store::{Store, StoreError};

/// Render the stored state without changing it, in the owner's Pacific time zone.
pub(crate) fn line(store: &Store) -> Result<String, StoreError> {
    let state = store.owner_availability()?;
    let heard = store.owner_last_heard()?;
    let time = |millis| {
        jiff::Timestamp::from_millisecond(millis)
            .ok()
            .and_then(|instant| {
                jiff::tz::TimeZone::get("America/Los_Angeles")
                    .ok()
                    .map(|zone| instant.to_zoned(zone))
            })
            .map_or_else(
                || "unknown time".to_string(),
                |time| time.strftime("%Y-%m-%d %H:%M %Z").to_string(),
            )
    };
    let mut line = format!(
        "Owner: {}",
        if state.available { "available" } else { "away" }
    );
    if let Some(at) = state.changed_at {
        line.push_str(&format!(" since {}", time(at)));
    }
    if let Some(at) = heard {
        line.push_str(&format!("; last posted or answered {}", time(at)));
    }
    line.push_str(". Away is not approval; anything needing the owner's yes still waits.");
    Ok(line)
}
