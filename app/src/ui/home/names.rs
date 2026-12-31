//! Home role names and their fallback display.

use crate::ui;

/// A role's name as the page writes it: its display name, else its id capitalised.
pub(crate) fn name(role: &str) -> String {
    ui::display_names::shown(role).unwrap_or_else(|| id_name(role))
}

/// [`name`] with no display name: for text that is stored, which a later name must not be left in.
pub(crate) fn id_name(role: &str) -> String {
    match role {
        "owner" => "You".into(),
        "yardd" => "Yard".into(),
        _ => {
            let mut c = role.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}
