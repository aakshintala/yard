//! The pictures of a thread's entry in a channel's list (app.md, Files on a post in the app):
//! small squares in a wrapping row, in the post's order, each keeping its place while it loads,
//! after it fails, and once it is removed or missing. A press opens the picture at full size, or
//! reads a failed one again. Every other file is a row under them, as on a post.

use rune::{El, IntersectionSpec, SurfaceFit, Tx, col, el, row};
use rune_kit::Kit;

use super::{File, TILES, file_row, open, removable, want};
use crate::ui::State;
use crate::ui::icons::{RETRY, mark};
use crate::ui::post_actions::At;

/// A thumbnail's side.
pub(crate) const SIDE: f32 = 72.0;
/// The space between thumbnails.
const GAP: f32 = 8.0;
/// The Retry icon's size, the same at every text size.
const ICON: f32 = 24.0;

/// The files of an entry: see the module's header.
pub(crate) fn on_entry(origin: &str, at: At, list: &[File], k: &Kit) -> Option<El> {
    if list.is_empty() {
        return None;
    }
    let mut pictures = row().w_full().min_w(0.0).flex_wrap().items_start().gap(GAP);
    let mut rows = col().w_full().min_w(0.0).gap(6.0);
    let (mut drawn, mut others) = (false, false);
    for f in list {
        if f.image().is_none() {
            rows = rows.child(file_row(origin, at, f, k));
            others = true;
            continue;
        }
        pictures = pictures.child(if f.removed || f.missing {
            // The sentence, as wide as its words need and at most the row's width. A file's name
            // may have nowhere to break.
            file_row(origin, at, f, k)
                .wrap_anywhere()
                .min_w(0.0)
                .shrink()
        } else {
            square(origin, at, f, k)
        });
        drawn = true;
    }
    Some(match (drawn, others) {
        (true, true) => col()
            .w_full()
            .min_w(0.0)
            .gap(6.0)
            .child(pictures)
            .child(rows),
        (true, false) => pictures,
        _ => rows,
    })
}

/// One picture: the square it keeps from the start, filled by its pixels once they are read.
fn square(origin: &str, at: At, f: &File, k: &Kit) -> El {
    let id = f.id;
    let (pixels, failed) = TILES.with(|t| {
        t.borrow()
            .get(&(origin.to_owned(), id))
            .map_or((None, false), |i| (super::ready(i), i.error().is_some()))
    });
    let (seen, pressed, file) = (origin.to_owned(), origin.to_owned(), f.clone());
    let (label, help) = if failed {
        (
            format!("Image, {}, could not be loaded, Retry", f.name),
            format!("{} could not be loaded. Retry", f.name),
        )
    } else if pixels.is_none() {
        (format!("Image, {}, loading", f.name), f.name.clone())
    } else {
        (format!("Image, {}", f.name), f.name.clone())
    };
    let mut out = el()
        .key(format!("file-{id}"))
        .w(SIDE)
        .h(SIDE)
        .shrink_by(0.0)
        .radius(8.0)
        .clip_soft(8.0)
        .fill(k.c.bg_deep)
        .role("button")
        .focusable(true)
        .label(label)
        .help(help)
        // Read just before the square enters the channel list, even at a clipped edge.
        .on_intersection(
            IntersectionSpec::new()
                .root("channel-list")
                .root_margin_all(SIDE),
            move |st: &mut State, entry, _: &mut Tx| {
                if entry.is_intersecting {
                    want(st, &seen, id);
                }
            },
        )
        .on_press(move |st: &mut State| {
            if failed {
                want(st, &pressed, id);
            } else {
                open(st, pressed.clone(), &file);
            }
        });
    out = removable(out, origin, at, f);
    if let Some(p) = pixels {
        out = out.pixels_fit(&p, SurfaceFit::Fill);
    } else if failed {
        out = out.center().child(mark(&RETRY, ICON, k.c.text_muted));
    }
    out
}
