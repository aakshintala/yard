//! The Yard app: a native client of the console (`yard/docs/design/app.md`).

#[cfg(test)]
#[macro_use]
mod fixtures;

pub mod address;
pub mod bundle;
pub mod client;
pub mod ended;
pub mod flags;
pub mod pictures;
pub mod platform;
pub mod prefs;
pub mod profile;
pub mod push_key;
mod speed;
pub mod time;
pub mod ui;

#[cfg(test)]
mod access_tests;
#[cfg(test)]
mod access_walk;
#[cfg(test)]
mod fixture_audit;
#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod macro_mods_tests;
#[cfg(test)]
mod qa;
#[cfg(test)]
mod shots;
#[cfg(test)]
pub(crate) mod ui_tests;
