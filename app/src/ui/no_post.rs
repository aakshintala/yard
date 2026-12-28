//! A `#<n>` in a post (app.md, Links in a post): the press reads post `<n>`, which the console
//! answers with the thread holding it, wherever it lives, and opens that thread at the post. A
//! post the console does not hold opens this page, "No post #<n>" with Back.

use crate::ui::Fit as _;
use rune::{El, Tx, col, row, text};
use rune_kit::Kit;

use super::{Device, Screen, State, attach};
use crate::client::thread::holding;

pub(crate) struct NoPost {
    pub(crate) post: u64,
}

/// Reads post `n` and opens the thread holding it, scrolled to it and marked; a post that is
/// not there opens [`NoPost`], and a read that fails says so and opens nothing.
pub(crate) fn open(st: &mut State, n: u64, tx: &mut Tx) {
    let Some(origin) = st.kept() else { return };
    let from = origin.clone();
    let work = move |f: &dyn crate::client::Fetch| holding(f, &from, n);
    let started = super::run(st, work, move |st, answer, tx| match answer {
        // A link goes to the thread's home, with the thread beside it (app.md, On the Mac).
        Ok(Some(th)) => super::places::route(st, th.id, |st| {
            super::thread::open_at(st, origin, th.id, th.title, n);
        }),
        Ok(None) => super::push(st, Screen::NoPost(NoPost { post: n })),
        Err(_) => attach::notice(st, format!("Could not read post #{n}"), tx),
    });
    if !started {
        attach::notice(st, format!("Could not read post #{n}"), tx);
    }
}

pub(crate) fn view(p: &NoPost, k: &Kit, back: bool, _device: &Device) -> El {
    let mut bar = row().w_full().min_h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(super::icons::back(k));
    }
    let line = text(format!("No post #{}", p.post))
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .grow(1.0)
        .min_w(0.0)
        .fit(k)
        .key("post-missing");
    col()
        .key("no-post")
        .w_full()
        .h_full()
        .child(bar)
        .child(col().w_full().px(16.0).pt(8.0).child(line))
}
