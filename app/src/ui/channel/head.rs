//! A channel's header (console-api.md, The phone, "A channel's top"): Back, the place's name,
//! and one quiet line of "<n> threads, <m> need you". On a role's page the name and the line
//! are one button, which opens the role's sheet.

use rune::{El, col, row, text};
use rune_kit::Kit;

use super::{Channel, Place, Read};
use crate::client::topics;
use crate::ui::{Device, State, card, sheet};

/// The header's quiet line: "<n> threads, <m> need you", with no count of none that need the
/// owner and "1 needs you" for one. `n` and `m` are `None` where only a part of the place is
/// read: the threads then read "<loaded>+ threads" and the count that need the owner is left
/// out, as a part of it would be wrong.
fn line(loaded: usize, n: Option<u32>, m: Option<u32>) -> String {
    let threads = match n {
        Some(1) => "1 thread".to_owned(),
        Some(n) => format!("{n} threads"),
        None => format!("{loaded}+ threads"),
    };
    match m {
        None | Some(0) => threads,
        Some(1) => format!("{threads}, 1 needs you"),
        Some(m) => format!("{threads}, {m} need you"),
    }
}

/// The counts of the whole place. With every page read they are the rows'; with older pages
/// still to read, the nav's counts of the place, as the rows are only the newest.
fn counts(c: &Channel) -> String {
    let loaded = c.rows.len();
    if c.next_before.is_none() {
        let owed = c.rows.iter().filter(|r| r.needs_you()).count();
        return line(loaded, Some(loaded as u32), Some(owed as u32));
    }
    let whole = c.nav.as_ref().map(|nav| match &c.place {
        Place::Channel(topics::Channel::General, _) => {
            (Some(nav.general.open), Some(nav.general.needs_you))
        }
        Place::Channel(topics::Channel::Work(slug), _) => nav
            .works
            .iter()
            .find(|w| w.slug == *slug)
            .map_or((None, None), |w| (Some(w.open), Some(w.needs_you))),
        // The nav counts a role's threads that need the owner, and not all of them.
        Place::Role(role) => (
            None,
            nav.direct
                .iter()
                .find(|d| d.role == *role)
                .map(|d| d.needs_you),
        ),
    });
    let (n, m) = whole.unwrap_or((None, None));
    line(loaded, n, m)
}

/// A header line wraps and then ends with "…" after two lines at every text size and width, so
/// nothing runs past the edge. The name's width is set by the caller, beside the controls.
fn capped(words: El) -> El {
    words.wrap().max_lines(2)
}

/// The name at the top: "# <name>" for a channel, "#<name>" in a card, and a role's own name.
fn heading(place: &Place, in_card: bool) -> String {
    match place {
        Place::Channel(..) if in_card => format!("#{}", place.title()),
        Place::Channel(..) => format!("# {}", place.title()),
        Place::Role(_) => place.title(),
    }
}

/// The least width a hidden channel's name is given beside its header's controls.
const NAME_ROOM: f32 = 130.0;

/// Whether the place is a channel that is hidden from the sidebar.
fn hidden(c: &Channel) -> bool {
    let Place::Channel(crate::client::topics::Channel::Work(slug), _) = &c.place else {
        return false;
    };
    c.nav
        .as_ref()
        .is_some_and(|n| n.works.iter().any(|w| &w.slug == slug && w.hidden))
}

/// Back when a screen is under it, then the place's name over the quiet line of counts once
/// the threads are read, the line held blank until then; in a card the counts follow the name
/// on its line.
pub(in crate::ui) fn head(c: &Channel, back: bool, k: &Kit, device: &Device) -> El {
    let mut bar = card::bar(device);
    if back {
        bar = bar.child(crate::ui::icons::back(k));
    }
    // The whole name is what a reader of the screen hears, and a Mac's tooltip shows it whole
    // where the name is cut.
    let name = capped(card::title(heading(&c.place, card::on(device)), device, k))
        .min_w(0.0)
        .help_when_truncated(c.place.title())
        .key("channel-name");
    let counts = match c.read {
        Read::Ready => Some(
            capped(text(counts(c)).font(k.ty.small).color(k.c.text_faint))
                .min_w(0.0)
                .key("channel-counts"),
        ),
        Read::Loading => card::waiting(false, device, k),
        Read::Failed => card::waiting(true, device, k),
    };
    if card::on(device) {
        // The name shrinks to the width left beside the counts and the controls, never they to it.
        let mut words = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(8.0)
            .center_y()
            .child(name.shrink());
        if let Some(counts) = counts {
            words = words.child(counts.shrink());
        }
        return bar.child(about(c, words, k));
    }
    // Outside a card the counts sit under the name, so while the read is out (or failed) the
    // line is held blank at the counts' height: the name does not move when they land (t-1056).
    // Blank, not a placeholder, which would read as a value.
    let counts = counts.unwrap_or_else(|| capped(text(" ").font(k.ty.small).color(k.c.text_faint)));
    // A hidden channel's header also holds "Show in sidebar": the name keeps room of its own, so
    // that button goes under it before the name is squeezed.
    let room = if hidden(c) { NAME_ROOM } else { 0.0 };
    let words = col().grow(1.0).min_w(room).child(name).child(counts);
    bar.child(about(c, words, k))
}

/// On a role's page, `words` as the button that opens and shuts the role's sheet, shown pressed
/// while the sheet is on top. It is as wide as its words, in the room `words` would take.
fn about(c: &Channel, words: El, k: &Kit) -> El {
    let Place::Role(role) = &c.place else {
        return words;
    };
    let title = c.place.title();
    let label = match matches!(c.read, Read::Ready).then(|| counts(c)) {
        Some(counts) => format!("About {title}, {counts}"),
        None => format!("About {title}"),
    };
    let role = role.clone();
    let mut pill = row()
        .key("channel-about")
        .min_w(0.0)
        .min_h(44.0)
        .px(8.0)
        .radius(8.0)
        .center_y()
        .role("button")
        .label(label)
        .a11y_selected(c.about_open)
        .on_press(move |st: &mut State| sheet::toggle(st, &role))
        .child(words);
    if c.about_open {
        pill = pill.fill(k.c.pressed);
    }
    row().grow(1.0).min_w(0.0).child(pill)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quiet_line_counts_threads_and_those_that_need_you() {
        assert_eq!(line(0, Some(0), Some(0)), "0 threads");
        assert_eq!(line(1, Some(1), Some(0)), "1 thread");
        assert_eq!(line(2, Some(2), Some(1)), "2 threads, 1 needs you");
        assert_eq!(line(3, Some(3), Some(2)), "3 threads, 2 need you");
    }

    #[test]
    fn a_part_of_a_place_says_how_many_are_read_and_leaves_out_what_it_cannot_count() {
        assert_eq!(line(30, None, Some(2)), "30+ threads, 2 need you");
        assert_eq!(line(30, None, None), "30+ threads");
    }
}
