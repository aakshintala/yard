//! Files on a post (app.md, ticket 21; console-api.md, Amendment 2026-12-06 (12)), and an image
//! at full size. An image draws in the post at most [`TALL`] points tall and the post's width,
//! several in a wrapping row, its space reserved from its width and height and its pixels read
//! when it nears the screen, held under a budget of memory. A press opens it as a screen of its
//! own, fitted and read with every pixel it has, that a pinch zooms and a drag pans; the scroll
//! wheel does not zoom it. Any other kind is a row: a sign for its kind, its name and its size,
//! which opens the console's viewer in the system's browser.

use crate::ui::Fit as _;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};

use rune::{El, Pixels, SurfaceFit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Stage, StageZoom};

use super::{Device, Screen, State, attach};
use crate::client::files::{self, File};

/// The tallest an image draws in a post.
pub const TALL: f32 = 360.0;
/// The longest side a tile in a post is decoded at: its width and [`TALL`] at three pixels to
/// the point, which the screen shows no finer.
const TILE_SIDE: u32 = 1200;
/// The longest side the full-size screen decodes at: what a GPU texture holds. An image under
/// it is drawn with every pixel it has.
const FULL_SIDE: u32 = 8192;
/// The most pixel memory the tiles hold; the oldest read go first.
const TILE_BYTES: usize = 64 * 1024 * 1024;
/// The bar over the full-size image.
const BAR: f32 = 48.0;

type Key = (String, u64);

/// The tiles decoded for drawing, held under [`TILE_BYTES`].
#[derive(Default)]
struct Tiles {
    held: HashMap<Key, (Pixels, usize)>,
    /// The order they were read in, the oldest first.
    order: VecDeque<Key>,
    bytes: usize,
}

/// The one image the full-size screen shows.
#[derive(Default)]
struct Full {
    key: Option<Key>,
    pixels: Option<Pixels>,
    /// The width and height of `pixels`.
    size: Option<(u32, u32)>,
    /// The read or the decode failed: the screen says so and offers Retry.
    failed: bool,
}

thread_local! {
    /// Tiles by origin and id. The UI thread's only.
    static IMAGES: RefCell<Tiles> = RefCell::new(Tiles::default());
    /// Those asked for and not failed or let go: each is asked for once.
    static ASKED: RefCell<HashSet<Key>> = RefCell::new(HashSet::new());
    static FULL: RefCell<Full> = RefCell::new(Full::default());
}

/// Forgets every image, as a new state starts.
pub fn forget() {
    IMAGES.with(|i| *i.borrow_mut() = Tiles::default());
    ASKED.with(|a| a.borrow_mut().clear());
    drop_full();
}

/// Lets go of the full-size image, as its screen closes.
pub fn drop_full() {
    FULL.with(|f| *f.borrow_mut() = Full::default());
}

fn pixels(origin: &str, id: u64) -> Option<Pixels> {
    IMAGES.with(|i| {
        i.borrow()
            .held
            .get(&(origin.to_owned(), id))
            .map(|(p, _)| p.clone())
    })
}

/// Whether image `id` of `origin` is read and decoded for its post.
pub fn loaded(origin: &str, id: u64) -> bool {
    pixels(origin, id).is_some()
}

/// Whether image `id` of `origin` is read and decoded at full size.
pub fn full_loaded(origin: &str, id: u64) -> bool {
    FULL.with(|f| {
        let f = f.borrow();
        f.pixels.is_some() && f.key.as_ref().is_some_and(|k| k.0 == origin && k.1 == id)
    })
}

/// Whether reading image `id` of `origin` at full size failed.
#[cfg(test)]
pub fn full_failed(origin: &str, id: u64) -> bool {
    full(origin, id).1
}

/// The width and height the full-size image of `origin` and `id` was decoded at.
#[cfg(test)]
pub fn full_size(origin: &str, id: u64) -> Option<(u32, u32)> {
    FULL.with(|f| {
        let f = f.borrow();
        f.key.as_ref().filter(|k| k.0 == origin && k.1 == id).and(f.size)
    })
}

/// Keeps a tile, letting go of the oldest while the tiles hold more than [`TILE_BYTES`]. One
/// that is let go is asked for again when it next nears the screen.
fn keep(at: Key, w: u32, h: u32, rgba: Vec<u8>) {
    let size = w as usize * h as usize * 4;
    let evicted: Vec<Key> = IMAGES.with(|i| {
        let mut t = i.borrow_mut();
        if let Some((_, old)) = t.held.insert(at.clone(), (Pixels::from_rgba(w, h, rgba), size)) {
            t.bytes -= old;
            t.order.retain(|k| *k != at);
        }
        t.order.push_back(at);
        t.bytes += size;
        let mut gone = Vec::new();
        while t.bytes > TILE_BYTES && t.order.len() > 1 {
            let Some(old) = t.order.pop_front() else {
                break;
            };
            if let Some((_, n)) = t.held.remove(&old) {
                t.bytes -= n;
            }
            gone.push(old);
        }
        gone
    });
    ASKED.with(|a| evicted.iter().for_each(|k| {
            a.borrow_mut().remove(k);
        }));
}

/// Reads and decodes image `id` of `origin` for its post, off the UI thread, once.
pub fn want(st: &mut State, origin: &str, id: u64) {
    let at = (origin.to_owned(), id);
    if !ASKED.with(|a| a.borrow_mut().insert(at.clone())) {
        return;
    }
    let get = at.clone();
    let work = move |fetch: &dyn crate::client::Fetch| {
        files::get(fetch, &get.0, get.1)
            .ok()
            .and_then(|bytes| crate::pictures::rgba(&bytes, TILE_SIDE))
    };
    let started = super::run(st, work, move |_, decoded, _| match decoded {
        Some((w, h, rgba)) => keep(at, w, h, rgba),
        // A failed read is tried again when the image next nears the screen.
        None => {
            ASKED.with(|a| a.borrow_mut().remove(&at));
        }
    });
    if !started {
        ASKED.with(|a| a.borrow_mut().remove(&(origin.to_owned(), id)));
    }
}

/// Reads and decodes image `id` of `origin` with every pixel it has, for its own screen. A
/// failure is shown there, with Retry, which asks again.
pub fn want_full(st: &mut State, origin: &str, id: u64) {
    let at = (origin.to_owned(), id);
    FULL.with(|f| {
        *f.borrow_mut() = Full {
            key: Some(at.clone()),
            ..Full::default()
        }
    });
    let get = at.clone();
    let work = move |fetch: &dyn crate::client::Fetch| {
        files::get(fetch, &get.0, get.1)
            .ok()
            .and_then(|bytes| crate::pictures::rgba(&bytes, FULL_SIDE))
    };
    let started = super::run(st, work, move |_, decoded, _| {
        FULL.with(|f| {
            let mut f = f.borrow_mut();
            // An answer for an image since closed or replaced is let go.
            if f.key.as_ref() != Some(&at) {
                return;
            }
            match decoded {
                Some((w, h, rgba)) => {
                    f.pixels = Some(Pixels::from_rgba(w, h, rgba));
                    f.size = Some((w, h));
                }
                None => f.failed = true,
            }
        });
    });
    if !started {
        drop_full();
    }
}

fn full(origin: &str, id: u64) -> (Option<Pixels>, bool) {
    FULL.with(|f| {
        let f = f.borrow();
        match &f.key {
            Some(k) if k.0 == origin && k.1 == id => (f.pixels.clone(), f.failed),
            _ => (None, false),
        }
    })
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
    want_full(st, &origin, file.id);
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
    // Tall enough for Back at a large text size, which the kit grows with the text.
    let bar_h = BAR.max(k.text_size(24.0));
    let mut bar = row()
        .key("image-bar")
        .w_full()
        .h(bar_h + device.band)
        .pt(device.band)
        .pl(16.0 + device.controls)
        .pr(16.0)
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
            .fit(k)
            .key("image-name"),
    );
    // The stage is what the stack leaves under the bar: the bottom bar keeps its room clear
    // (`bar::CLEAR`) on this screen too, so the picture fits that height at every text size.
    let size = [
        device.pane[0],
        (device.pane[1] - bar_h - device.band - super::bar::CLEAR).max(0.0),
    ];
    let (pixels, failed) = full(&i.origin, i.id);
    let body = match pixels {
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
        None if failed => {
            let (origin, id) = (i.origin.clone(), i.id);
            el().w_full().grow(1.0).center().child(
                col()
                    .gap(8.0)
                    .items_center()
                    .child(
                        text("This image could not be loaded.")
                            .font(k.ty.ui)
                            .color(k.c.text_muted)
                            .key("image-failed"),
                    )
                    .child(
                        Button::new("Retry")
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |st: &mut State| want_full(st, &origin, id))
                            .build(k)
                            .key("image-retry"),
                    ),
            )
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
        .on_press(move |_: &mut State, tx: &mut Tx| crate::platform::open_url(tx, &url))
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
                .fit(k),
        )
        .child(
            text(attach::size(f.size))
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
}

/// Whether the post draws an image tile: its text then ends above a block that is not text.
pub fn has_tile(list: &[File]) -> bool {
    list.iter().any(|f| f.image().is_some() && !f.removed && !f.missing)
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

    #[test]
    fn tiles_are_held_under_the_budget_and_the_oldest_is_asked_for_again() {
        forget();
        let side = 2048;
        let key = |id| ("https://yard.example".to_owned(), id);
        for id in 1..=5 {
            ASKED.with(|a| a.borrow_mut().insert(key(id)));
            keep(key(id), side, side, vec![0; side as usize * side as usize * 4]);
        }
        // Five of 16 MiB are over 64 MiB: the first is let go, the rest stay.
        assert!(!loaded("https://yard.example", 1));
        assert!((2..=5).all(|id| loaded("https://yard.example", id)));
        assert!(!ASKED.with(|a| a.borrow().contains(&key(1))), "it is asked for again when it nears");
        assert!(ASKED.with(|a| a.borrow().contains(&key(5))));
        forget();
    }
}
