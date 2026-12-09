//! Files on a post (app.md, ticket 21; console-api.md, Amendment 2026-12-06 (12)), and an image
//! at full size. An image draws in the post at most [`TALL`] points tall and the post's width,
//! several in a wrapping row, its space reserved from its width and height and its pixels read
//! when it nears the screen. A press opens it as a screen of its own, fitted, that a pinch zooms
//! and a drag pans; the scroll wheel does not zoom it. Any other kind is a row: a sign for its
//! kind, its name and its size, which opens the console's viewer in the system's browser.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use rune::{El, Pixels, SurfaceFit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Stage, StageZoom};

use super::{Device, Screen, State, attach};
use crate::client::files::{self, File};

/// The tallest an image draws in a post.
pub const TALL: f32 = 360.0;
/// The longest side an image is decoded at: its full-size screen needs no more.
const SIDE: u32 = 2048;
/// The bar over the full-size image.
const BAR: f32 = 48.0;

thread_local! {
    /// Images decoded for drawing, by origin and id. The UI thread's only.
    static IMAGES: RefCell<HashMap<(String, u64), Pixels>> = RefCell::new(HashMap::new());
    /// Those asked for and not failed: each is asked for once.
    static ASKED: RefCell<HashSet<(String, u64)>> = RefCell::new(HashSet::new());
}

/// Forgets every image, as a new state starts.
pub fn forget() {
    IMAGES.with(|i| i.borrow_mut().clear());
    ASKED.with(|a| a.borrow_mut().clear());
}

fn pixels(origin: &str, id: u64) -> Option<Pixels> {
    IMAGES.with(|i| i.borrow().get(&(origin.to_owned(), id)).cloned())
}

/// Whether image `id` of `origin` is read and decoded.
pub fn loaded(origin: &str, id: u64) -> bool {
    pixels(origin, id).is_some()
}

/// Reads and decodes image `id` of `origin` off the UI thread, once.
pub fn want(st: &mut State, origin: &str, id: u64) {
    let at = (origin.to_owned(), id);
    if !ASKED.with(|a| a.borrow_mut().insert(at.clone())) {
        return;
    }
    let get = at.clone();
    let work = move |fetch: &dyn crate::client::Fetch| {
        files::get(fetch, &get.0, get.1)
            .ok()
            .and_then(|bytes| crate::pictures::rgba(&bytes, SIDE))
    };
    let started = super::run(st, work, move |_, decoded, _| match decoded {
        Some((w, h, rgba)) => {
            IMAGES.with(|i| i.borrow_mut().insert(at, Pixels::from_rgba(w, h, rgba)));
        }
        // A failed read is tried again when the image next nears the screen.
        None => {
            ASKED.with(|a| a.borrow_mut().remove(&at));
        }
    });
    if !started {
        ASKED.with(|a| a.borrow_mut().remove(&(origin.to_owned(), id)));
    }
}

/// An image at full size, on a screen of its own.
pub struct Image {
    pub origin: String,
    pub id: u64,
    pub name: String,
    natural: [f32; 2],
    pub zoom: StageZoom,
}

/// Opens image `file` of `origin` at full size.
pub fn open(st: &mut State, origin: String, file: &File) {
    let (w, h) = file.image().unwrap_or((1, 1));
    want(st, &origin, file.id);
    super::push(
        st,
        Screen::Image(Image {
            origin,
            id: file.id,
            name: file.name.clone(),
            natural: [w as f32, h as f32],
            zoom: StageZoom::default(),
        }),
    );
}

/// The zoom of the image drawn, or a spare when it has closed under a gesture.
fn zoom(st: &mut State) -> &mut StageZoom {
    let top = *st.nav.top();
    let State { screens, spare_zoom, .. } = st;
    screens
        .iter_mut()
        .find_map(|(i, s)| match s {
            Screen::Image(img) if *i == top => Some(&mut img.zoom),
            _ => None,
        })
        .unwrap_or(spare_zoom)
}

pub fn view(i: &Image, k: &Kit, back: bool, device: &Device) -> El {
    let mut bar = row()
        .key("image-bar")
        .w_full()
        .h(BAR)
        .px(16.0)
        .gap(8.0)
        .center_y();
    if back {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(super::back)
                .build(k)
                .key("back"),
        );
    }
    bar = bar.child(
        text(i.name.clone())
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .truncate()
            .key("image-name"),
    );
    let size = [device.pane[0], (device.pane[1] - BAR).max(0.0)];
    let body = match pixels(&i.origin, i.id) {
        Some(p) => {
            let image = el()
                .key("image-full")
                .role("image")
                .label(i.name.clone())
                .pixels_fit(&p, SurfaceFit::Fill);
            el().key("image-stage")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(Stage::new(zoom, i.natural, image).build(&i.zoom, k, size))
        }
        None => el().w_full().grow(1.0).center().child(
            text("Loading")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .key("image-loading"),
        ),
    };
    col()
        .key("image")
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .child(bar)
        .child(body)
}

/// The width an image tile draws at: [`TALL`] high at most, and no wider than its pixels. The
/// post's width caps it as it is laid out.
fn tile_width(w: u32, h: u32) -> f32 {
    let tall = (h as f32).min(TALL);
    w as f32 * tall / h as f32
}

/// One image in a post: its space kept from its size until its pixels come, and a press that
/// opens it at full size.
fn tile(origin: &str, f: &File, w: u32, h: u32, k: &Kit) -> El {
    let (seen, opens, file) = (origin.to_owned(), origin.to_owned(), f.clone());
    let id = f.id;
    let mut out = el()
        .key(format!("file-{id}"))
        .w_full()
        .max_w(tile_width(w, h))
        .aspect_ratio(w as f32 / h as f32)
        .radius(8.0)
        .clip_soft(8.0)
        .fill(k.c.bg_deep)
        .role("button")
        .label(f.name.clone())
        .on_visible(move |st: &mut State, on: bool, _: &mut Tx| {
            if on {
                want(st, &seen, id);
            }
        })
        .on_press(move |st: &mut State| open(st, opens.clone(), &file));
    if let Some(p) = pixels(origin, id) {
        out = out.pixels_fit(&p, SurfaceFit::Fill);
    }
    out
}

/// A file that is not drawn: its kind, its name and its size, opening the viewer; or the line
/// that it was removed or is missing.
fn file_row(origin: &str, f: &File, k: &Kit) -> El {
    let key = format!("file-{}", f.id);
    if f.removed || f.missing {
        let line = match f.removed {
            true => format!("{} was removed", f.name),
            false => format!("{} is missing", f.name),
        };
        return text(line)
            .font(k.ty.small)
            .color(k.c.text_muted)
            .wrap()
            .key(key);
    }
    let url = files::viewer(origin, f.id);
    row()
        .key(key)
        .max_w(420.0)
        .min_w(0.0)
        .gap(10.0)
        .center_y()
        .px(10.0)
        .py(8.0)
        .radius(8.0)
        .fill(k.c.bg_deep)
        .border(1.0, k.c.border_muted)
        .role("link")
        .label(format!("{}, {}", f.name, attach::size(f.size)))
        .on_press_tx(move |_: &mut State, tx: &mut Tx| crate::platform::open_url(tx, &url))
        .child(
            text(f.kind.to_uppercase())
                .font(k.ty.text_xsmall)
                .color(k.c.text_muted)
                .px(6.0)
                .py(2.0)
                .radius(4.0)
                .border(1.0, k.c.border_muted)
                .a11y_hidden(),
        )
        .child(
            text(f.name.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .min_w(0.0)
                .shrink()
                .truncate(),
        )
        .child(
            text(attach::size(f.size))
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
}

/// The files on a post: its images in a wrapping row, then a row for each other file.
pub fn on_post(origin: &str, list: &[File], k: &Kit) -> Option<El> {
    if list.is_empty() {
        return None;
    }
    let mut images = row().w_full().min_w(0.0).flex_wrap().items_start().gap(6.0);
    let mut drawn = false;
    let mut out = col().w_full().min_w(0.0).gap(6.0);
    for f in list {
        match f.image() {
            Some((w, h)) if !f.removed && !f.missing => {
                images = images.child(tile(origin, f, w, h, k));
                drawn = true;
            }
            _ => out = out.child(file_row(origin, f, k)),
        }
    }
    if drawn {
        out = col().w_full().min_w(0.0).gap(6.0).child(images).child(out);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_is_at_most_360_tall_and_no_wider_than_its_pixels() {
        assert_eq!(tile_width(1200, 640), 675.0);
        assert_eq!(tile_width(600, 800), 270.0);
        assert_eq!(tile_width(200, 100), 200.0);
    }
}
