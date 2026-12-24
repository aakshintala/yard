//! Headless screen tests and their shared helpers.

mod about;
mod checks;
mod ended;
mod field;
mod home;
mod home_support;
mod lookup;
mod reads;
mod stub;
mod support;

pub(crate) use home::rect;
pub(crate) use home_support::*;
pub(crate) use lookup::{click, element, finger_tap, on_screen, shown, tap};
pub(crate) use reads::pull_down;
pub(crate) use stub::shown_stub;
pub(crate) use support::*;
