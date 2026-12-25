//! The Tickets list's repository switch (console-api.md, "The Tickets place"; t-1706): All and
//! one choice for each repository read since the app started, the choice kept on the device, and
//! the one way a repository is named on the switch and on a row.

use rune::{El, row, text};
use rune_kit::Kit;

use super::{State, Tickets, find};

/// The preference holding the `owner/name` chosen, or null for All.
pub(crate) const KEPT_REPO: &str = "tickets-repo";

/// What a list's switch holds.
#[derive(Default)]
pub(super) struct Choice {
    /// The `owner/name` of each repository read since the app started, as this list last saw it.
    seen: Vec<String>,
    /// The repository chosen, kept or pressed; `None` is All.
    picked: Option<String>,
    /// The owner pressed it here, so it stays with no ticket of it read.
    pressed: bool,
    /// The repository the closed pages kept are read for.
    pub(super) read_for: Option<String>,
    /// How often `read_for` has changed: a closed page asked for before the last change is
    /// dropped.
    pub(super) generation: u64,
}

impl Choice {
    /// The choice a list opens with: the one kept, over the repositories `seen`.
    pub(super) fn open(kept: Option<String>, seen: Vec<String>) -> Choice {
        let mut choice = Choice {
            seen,
            picked: kept,
            ..Choice::default()
        };
        choice.read_for = choice.current().map(str::to_owned);
        choice
    }

    /// The repository shown, `None` for every one. A kept choice waits, stored, for a ticket of
    /// its repository to be read; it then holds even while that is the only one read and no
    /// switch is drawn.
    pub(super) fn current(&self) -> Option<&str> {
        self.picked
            .as_deref()
            .filter(|p| self.pressed || self.seen.iter().any(|s| s == p))
    }

    /// Whether a row of the repository `full` is shown.
    pub(super) fn shows(&self, full: &str) -> bool {
        self.current().is_none_or(|r| r == full)
    }

    /// The repository a row of `full` names: with All chosen, and none from a console that does
    /// not send it.
    pub(super) fn on_row(&self, full: &str) -> Option<String> {
        (self.current().is_none() && !full.is_empty()).then(|| name(full, &self.seen))
    }
}

fn short(full: &str) -> &str {
    full.rsplit('/').next().unwrap_or(full)
}

/// A repository as the switch and the rows name it: the name after the slash, its first letter
/// capital; the whole `owner/name` when another in `seen` has that name too.
pub(in crate::ui) fn name(full: &str, seen: &[String]) -> String {
    let own = short(full);
    if seen
        .iter()
        .any(|o| o != full && short(o).eq_ignore_ascii_case(own))
    {
        return full.to_owned();
    }
    let mut letters = own.chars();
    letters
        .next()
        .map(|c| c.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// Brings list `uid`'s switch up to the repositories read, and when that or a press changes the
/// repository shown, drops the closed pages of the last one and reads Done's first page anew.
pub(super) fn sync(st: &mut State, uid: u64) {
    let Some(origin) = find(st, uid).map(|t| t.origin.clone()) else {
        return;
    };
    let seen = st.last.repos(&origin);
    let Some(t) = find(st, uid) else { return };
    t.choice.seen = seen;
    if t.choice.current() == t.choice.read_for.as_deref() {
        return;
    }
    t.choice.read_for = t.choice.current().map(str::to_owned);
    t.choice.generation += 1;
    t.closed.clear();
    t.closed_read = false;
    t.next_before = None;
    t.paging = false;
    if matches!(t.read, super::Read::Ready(_)) {
        t.join();
    }
    if t.tab == super::Tab::Done {
        super::more(st, uid);
    }
}

/// A press on the switch: shows `repo` and keeps it for the next time.
fn choose(st: &mut State, uid: u64, repo: Option<String>) {
    let Some(t) = find(st, uid) else { return };
    t.choice.picked = repo.clone();
    t.choice.pressed = true;
    // A save that fails still holds the choice until the app quits.
    let _ = crate::prefs::set(&mut st.prefs, KEPT_REPO, &repo);
    sync(st, uid);
}

/// The switch, on one line that scrolls sideways; none with fewer than two repositories.
pub(super) fn switch(t: &Tickets, k: &Kit) -> Option<El> {
    let seen = &t.choice.seen;
    if seen.len() < 2 {
        return None;
    }
    let uid = t.uid;
    let mut choices: Vec<(String, Option<&String>)> =
        seen.iter().map(|r| (name(r, seen), Some(r))).collect();
    choices.sort_by_cached_key(|(words, _)| words.to_lowercase());
    choices.insert(0, ("All".to_owned(), None));
    let mut bar = row()
        .key("tickets-repos")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(4.0)
        .scroll_x()
        .role("tablist")
        .label("Repo");
    for (words, repo) in choices {
        let on = t.choice.current() == repo.map(String::as_str);
        let repo = repo.cloned();
        let key = format!("tickets-repo-{}", repo.as_deref().unwrap_or("all"));
        let said = repo.clone().unwrap_or_else(|| words.clone());
        bar = bar.child(
            row()
                .key(key)
                .shrink_by(0.0)
                .min_h(28.0)
                .px(12.0)
                .radius(14.0)
                .center_y()
                .fill(if on { k.c.bg_deep } else { k.c.bg_base })
                .role("tab")
                .label(said)
                .a11y_selected(on)
                .focusable(true)
                .on_press(move |st: &mut State| choose(st, uid, repo.clone()))
                .child(
                    text(words)
                        .font(if on { k.ty.small_medium } else { k.ty.small })
                        .color(k.c.text_base),
                ),
        );
    }
    Some(bar)
}

#[cfg(test)]
#[path = "tickets_repo_tests.rs"]
mod tests;
