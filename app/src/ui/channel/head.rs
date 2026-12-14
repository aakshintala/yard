//! A channel's header (console-api.md, The phone, "A channel's top"): Back, the place's name,
//! and one quiet line of "<n> threads, <m> need you".

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Channel, Read};
use crate::client::topics::Row;
use crate::ui::Fit as _;

/// The header's quiet line: "<n> threads, <m> need you", with no count of none that need the
/// owner and "1 needs you" for one.
fn counts(rows: &[Row]) -> String {
    let n = rows.len();
    let threads = match n {
        1 => "1 thread".to_owned(),
        n => format!("{n} threads"),
    };
    match rows.iter().filter(|r| r.needs_you()).count() {
        0 => threads,
        1 => format!("{threads}, 1 needs you"),
        m => format!("{threads}, {m} need you"),
    }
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
            text(counts(&c.rows))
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
    use serde_json::json;

    use super::*;

    fn row(id: u64, owes: &[&str]) -> Row {
        serde_json::from_value(json!({
            "id": id, "title": "t", "state": "open", "at": id, "last_at": id, "owes": owes
        }))
        .unwrap()
    }

    #[test]
    fn the_quiet_line_counts_threads_and_those_that_need_you() {
        assert_eq!(counts(&[]), "0 threads");
        assert_eq!(counts(&[row(1, &[])]), "1 thread");
        assert_eq!(counts(&[row(1, &["owner"]), row(2, &[])]), "2 threads, 1 needs you");
        assert_eq!(
            counts(&[row(1, &["owner"]), row(2, &["owner"]), row(3, &["surveyor"])]),
            "3 threads, 2 need you"
        );
    }
}
