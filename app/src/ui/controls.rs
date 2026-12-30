//! Shared UI controls implementation.

use super::*;

/// `at` on the device's clock. Under test it is UTC, so a kept drawing is the same in every
/// zone.
pub(crate) fn local(at: i64) -> LocalTime {
    if cfg!(test) {
        LocalTime::at_offset(at, 0)
    } else {
        LocalTime::at(at)
    }
}

/// A row's time, "2 Dec 12:10", in the device's zone.
pub(crate) fn when(at: i64) -> String {
    crate::time::format_local(local(at))
}

/// A text that is cut with "…" to one line at the device's own text size with the app's first
/// step, and wraps at a larger one, so large text loses no words.
pub(crate) trait Fit {
    fn fit(self, k: &Kit) -> Self;
}

impl Fit for El {
    fn fit(self, k: &Kit) -> Self {
        if text_size::larger_than_plain(k) {
            self.wrap()
        } else {
            self.truncate()
        }
    }
}

/// A button reading `label`, made by `make`, with the label free to wrap: a long label at a large
/// text size grows the button taller instead of running past the screen's side.
pub(crate) fn wrapping(label: String, k: &Kit, make: impl FnOnce(Button) -> Button) -> El {
    make(Button::new(label.clone()))
        .label_with(move |font, ink| text(label).font(font).color(ink).wrap().min_w(0.0))
        .build(k)
        .h_fit()
        .min_h(k.text_size(24.0))
        .min_w(0.0)
        .shrink()
}

/// A checkbox whose label wraps: the kit's label stays on one line, which runs past a phone's
/// side at a large text size. The box keeps `label` as its name; the words are drawn only, as a
/// child of the checkbox's own press target, so pressing them toggles it as pressing the box does.
pub(crate) fn check(c: Checkbox, label: String, k: &Kit) -> El {
    let words = text(label.clone())
        .font(k.ty.text_small.lh(k.text_size(24.0)))
        .color(k.c.std_text)
        .wrap()
        .min_w(0.0)
        .shrink()
        .a11y_hidden();
    c.label(label)
        .hide_label()
        .build(k)
        .w_full()
        .gap(12.0)
        .child(words)
}
