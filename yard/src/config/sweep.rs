//! `[roles] sweep_minutes`, `sweep_max_members` and `sweep_patient_minutes`:
//! how often a role's waiting stops, reminders and alerts go to one shared run,
//! how many one run takes, and how long patient ones wait (`docs/design/roles.md`, section 3, "The shared sweep").
//!
//! Holds: the three keys, their defaults and limits.
//!
//! Edit it for: a setting of the shared sweep.

use serde::de::Error as _;

/// The keys of `[roles]` this module reads out of it.
pub(crate) const SWEEP_KEYS: [&str; 3] = [
    "sweep_minutes",
    "sweep_max_members",
    "sweep_patient_minutes",
];

pub use crate::values::routing::Sweep;

/// The longest `[roles] sweep_minutes`: a day.
const MAX_SWEEP_MINUTES: i64 = 24 * 60;

/// Take the three keys out of the file's `[roles]` table, so the rest
/// deserializes as the roles' tables; with whether it had any.
pub(super) fn take(table: &mut toml::Table) -> Result<(Sweep, bool), toml::de::Error> {
    let mut sweep = Sweep::default();
    let Some(toml::Value::Table(roles)) = table.get_mut("roles") else {
        return Ok((sweep, false));
    };
    let given = SWEEP_KEYS.iter().any(|key| roles.contains_key(*key));
    match roles.remove("sweep_minutes") {
        Some(toml::Value::Integer(minutes)) if (0..=MAX_SWEEP_MINUTES).contains(&minutes) => {
            sweep.minutes = minutes as u64;
        }
        Some(_) => {
            return Err(toml::de::Error::custom(format!(
                "[roles] sweep_minutes is a whole number of minutes, 0 to {MAX_SWEEP_MINUTES}; \
                 0 turns the shared sweep off"
            )));
        }
        None => {}
    }
    match roles.remove("sweep_max_members") {
        Some(toml::Value::Integer(members)) if members >= 1 => {
            sweep.max_members = members as usize;
        }
        Some(_) => {
            return Err(toml::de::Error::custom(
                "[roles] sweep_max_members is a whole number of members, at least 1",
            ));
        }
        None => {}
    }
    match roles.remove("sweep_patient_minutes") {
        Some(toml::Value::Integer(minutes)) if (0..=MAX_SWEEP_MINUTES).contains(&minutes) => {
            sweep.patient_minutes = minutes as u64;
        }
        Some(_) => {
            return Err(toml::de::Error::custom(format!(
                "[roles] sweep_patient_minutes is a whole number of minutes, 0 to \
                 {MAX_SWEEP_MINUTES}; 0 makes no member patient"
            )));
        }
        None => {}
    }
    Ok((sweep, given))
}
