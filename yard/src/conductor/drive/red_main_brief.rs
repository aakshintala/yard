//! The section a review or a verify of a red main's fix is given: main's
//! failing checks, and how to mark a finding that says the change does not
//! fix them (order.md, Amendment 2026-12-12; t-683).

use super::RedMain;

/// Main's failing checks as a brief names them, and the commit they
/// failed at.
fn red_main_checks(red: &RedMain) -> (String, String) {
    let checks = match red.failed.is_empty() {
        true => "no check named".to_string(),
        false => red
            .failed
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", "),
    };
    let at = red
        .commit
        .as_ref()
        .map_or(String::new(), |commit| format!(" at {}", commit.0));
    (checks, at)
}

/// The section a review of a red main's fix is given: main's failing
/// checks, and how to mark a finding that says the change does not fix
/// them.
pub(super) fn red_main_review(repo: &str, red: &RedMain) -> String {
    let (checks, at) = red_main_checks(red);
    format!(
        "## Main is red\n\nThis ticket is marked as the fix for {repo}'s red main. \
         Main fails{at}: {checks}. While main is red, only a finding that says this change \
         does not fix that failure goes back to a fix round; every other finding is filed \
         as a follow-up ticket. Set `\"blocks_main\": true` on each finding that says \
         the change does not fix that failure, and on no other."
    )
}

/// The section a verify of a red main's fix is given: main's failing
/// checks, and how to mark a new finding that says the change still does
/// not fix them (t-683).
pub(super) fn red_main_verify(repo: &str, red: &RedMain) -> String {
    let (checks, at) = red_main_checks(red);
    format!(
        "## Main is red\n\nThis ticket is marked as the fix for {repo}'s red main. \
         Main fails{at}: {checks}. While main is red, only a finding that says this change \
         does not fix that failure goes back to a fix round; every other finding is filed \
         as a follow-up ticket. Give a `new` finding as `{{\"text\": \"...\", \
         \"blocks_main\": true}}` when it says the change does not fix that failure, \
         and as plain text otherwise."
    )
}
