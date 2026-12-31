//! The line naming the ticket a thread is about, as an open thread, a channel's entry and an
//! Recent row draw it (app.md, "The ticket a thread is about").

use rune::{El, row, text};
use rune_kit::Kit;

use crate::ui::{Fit as _, State, ticket};

/// The least height of a press area on a phone.
const TARGET: f32 = 44.0;

/// "About t-1: <title>"; none without both the ticket and its title.
pub(in crate::ui) fn words(id: Option<&str>, title: Option<&str>) -> Option<String> {
    Some(format!("About {}: {}", id?, title?))
}

/// The line in an Inbox row: one quiet line, not pressable, since the row opens the thread.
pub(in crate::ui) fn quiet(key: String, words: String, k: &Kit) -> El {
    drawn(words, k).fit(k).key(key)
}

fn drawn(words: String, k: &Kit) -> El {
    text(words).font(k.ty.small).color(k.c.text_muted)
}

/// The line as a link to ticket `id`'s page. `whole` wraps it, as an open thread shows it;
/// otherwise it is one line, as a channel's entry does.
pub(in crate::ui) fn link(
    key: String,
    id: String,
    words: String,
    whole: bool,
    k: &Kit,
    phone: bool,
) -> El {
    let line = drawn(words.clone(), k).grow(1.0).min_w(0.0);
    let line = if whole { line.wrap() } else { line.fit(k) };
    let press = row()
        .key(key)
        .w_full()
        .role("link")
        .label(words)
        .focusable(true)
        .on_press(move |st: &mut State| ticket::open(st, id.clone()))
        .child(line);
    // The words stay at the top of the taller press area.
    match phone {
        true => press.items_start().min_h(TARGET),
        false => press,
    }
}
