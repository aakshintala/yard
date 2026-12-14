//! A channel's header (console-api.md, The phone, "A channel's top"): Back, the place's name,
//! and one quiet line of "<n> threads, <m> need you".

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Channel, Place, Read};
use crate::client::topics;
use crate::ui::Fit as _;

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
            nav.direct.iter().find(|d| d.role == *role).map(|d| d.needs_you),
        ),
    });
    let (n, m) = whole.unwrap_or((None, None));
    line(loaded, n, m)
}

/// Back when a screen is under it, then the place's name over the quiet line of counts once
/// the threads are read.
pub(in crate::ui) fn head(c: &Channel, back: bool, k: &Kit) -> El {
    let mut bar = row().w_full().min_h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(crate::ui::back)
                .build(k)
                .key("back"),
        );
    }
    let mut words = col().grow(1.0).min_w(0.0).child(
        text(c.place.title())
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .fit(k),
    );
    if matches!(c.read, Read::Ready) {
        words = words.child(
            text(counts(c))
                .font(k.ty.small)
                .color(k.c.text_faint)
                .fit(k)
                .key("channel-counts"),
        );
    }
    bar.child(words)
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
