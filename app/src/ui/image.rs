//! Files on a post (app.md, ticket 21; console-api.md, Amendment 2026-12-06 (12)), and an image
//! at full size. An image draws in the post at most [`TALL`] points tall and the post's width,
//! several in a wrapping row, its space reserved from its width and height and its pixels read
//! when it nears the screen, held under a budget of memory. A press opens it as a screen of its
//! own, fitted and read with every pixel it has, that a pinch zooms and a drag pans; the scroll
//! wheel does not zoom it. Any other kind is a row: a sign for its kind, its name and its size,
//! which opens the console's viewer in the system's browser.
//!
//! Pictures are read and decoded by Rune's `ImageCache`, through the app's own fetcher (signed
//! in, as every read is): it runs each read once, off the UI thread, and wakes the window when
//! the pixels are ready. The cache holds an image only while a handle to it lives, so the app
//! keeps the handles: the tiles under [`TILE_BYTES`], and the one full-size image.

use crate::ui::Fit as _;
use super::icons::{RETRY, glyph};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

use rune::{AppHandle, El, Image as Picture, ImageCache, ImageError, ImageId, ImageLimits, SurfaceFit, Tx, col, el, row, text};
use rune_kit::{Kit, Stage, StageZoom};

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
pub(crate) const TILE_BYTES: usize = 64 * 1024 * 1024;
/// The bar over the full-size image.
const BAR: f32 = 48.0;

/// A picture larger than [`FULL_SIDE`] is still read and scaled down, as the app's own decoder
/// did before the cache: Rune's default refuses a source over 8192 a side. The source may be as
/// large as the `image` crate's default allocation, 512 MiB of pixels.
const LIMITS: ImageLimits = ImageLimits::new()
    .with_max_source_side(u32::MAX)
    .with_max_source_pixels(128 * 1024 * 1024)
    .with_max_source_alloc(512 * 1024 * 1024);

type Key = (String, u64);

/// The tiles asked for, held under [`TILE_BYTES`].
#[derive(Default)]
struct Tiles {
    /// In the order they were asked for, the oldest first.
    held: VecDeque<(Key, Picture)>,
}

impl Tiles {
    fn get(&self, at: &Key) -> Option<&Picture> {
        self.held.iter().find(|(k, _)| k == at).map(|(_, i)| i)
    }
}

thread_local! {
    /// The cache, made with the state when it has a handle to wake the window with. The UI
    /// thread's only, as are the handles below.
    static CACHE: RefCell<Option<ImageCache>> = const { RefCell::new(None) };
    static TILES: RefCell<Tiles> = RefCell::new(Tiles::default());
    /// The one image the full-size screen shows.
    static FULL: RefCell<Option<(Key, Picture)>> = const { RefCell::new(None) };
}

/// Forgets every image, as a new state starts, and makes the cache that reads them, which wakes
/// the window through `handle` as each lands. With no handle nothing is read.
pub fn forget(handle: Option<&AppHandle<State>>) {
    let cache = handle.map(|h| {
        let h = h.clone();
        // Each landing trims the tiles: an image still being read counts no bytes, so the budget
        // is met only as the tiles come in.
        ImageCache::new(Arc::new(move || h.update(|_, _| trim()))).with_default_limits(LIMITS)
    });
    CACHE.with(|c| *c.borrow_mut() = cache);
    TILES.with(|t| *t.borrow_mut() = Tiles::default());
    drop_full();
}

/// Runs `f` on the cache; `None` with no cache, when nothing is read.
pub(super) fn with_cache<R>(f: impl FnOnce(&ImageCache) -> R) -> Option<R> {
    CACHE.with(|c| c.borrow().as_ref().map(f))
}

/// Lets go of the full-size image, as its screen closes.
pub fn drop_full() {
    FULL.with(|f| *f.borrow_mut() = None);
}

/// The cache's key for image `id` of `origin`: the console's origin and the file's id, hashed,
/// so two consoles' files never share an entry.
fn image_id(at: &Key) -> ImageId {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(at.0.as_bytes());
    ctx.update(&[0]);
    ctx.update(&at.1.to_le_bytes());
    let mut id = [0; 32];
    id.copy_from_slice(ctx.finish().as_ref());
    id
}

/// Reads image `at` through the cache, decoded at most `side` on its longer side; `None` with no
/// cache. A read that failed before is let go of first, so this one reads again.
fn fetch(st: &State, at: &Key, side: u32, failed: Option<&Picture>) -> Option<Picture> {
    let (origin, id) = at.clone();
    let get = Arc::clone(&st.fetch);
    CACHE.with(|c| {
        let c = c.borrow();
        let cache = c.as_ref()?;
        if let Some(old) = failed {
            cache.evict(old.id());
        }
        Some(cache.fetch_keyed_scaled(image_id(at), side as f32, 1.0, move |_| {
            files::get(&*get, &origin, id)
                .map(Arc::from)
                .map_err(|e| ImageError(format!("{e:?}")))
        }))
    })
}

/// The pixels of a decoded image; `None` while it is read or when it failed.
fn ready(image: &Picture) -> Option<rune::Pixels> {
    image.size().map(|_| image.pixels().clone())
}

fn pixels(origin: &str, id: u64) -> Option<rune::Pixels> {
    TILES.with(|t| t.borrow().get(&(origin.to_owned(), id)).and_then(ready))
}

/// Whether image `id` of `origin` is read and decoded for its post.
pub fn loaded(origin: &str, id: u64) -> bool {
    pixels(origin, id).is_some()
}

/// Whether image `id` of `origin` is read and decoded at full size.
pub fn full_loaded(origin: &str, id: u64) -> bool {
    full(origin, id).0.is_some()
}

/// Whether reading image `id` of `origin` at full size failed.
#[cfg(test)]
pub fn full_failed(origin: &str, id: u64) -> bool {
    full(origin, id).1
}

/// Whether reading the tile of image `id` of `origin` failed.
#[cfg(test)]
pub fn tile_failed(origin: &str, id: u64) -> bool {
    TILES.with(|t| t.borrow().get(&(origin.to_owned(), id)).is_some_and(|i| i.error().is_some()))
}

/// How many tiles are held, and the bytes they have decoded.
#[cfg(test)]
pub fn held() -> (usize, usize) {
    TILES.with(|t| {
        let t = t.borrow();
        (t.held.len(), t.held.iter().map(|(_, i)| i.decoded_bytes()).sum())
    })
}

/// The width and height the tile of image `id` of `origin` was decoded at.
#[cfg(test)]
pub fn tile_size(origin: &str, id: u64) -> Option<(u32, u32)> {
    TILES.with(|t| {
        let t = t.borrow();
        let image = t.get(&(origin.to_owned(), id))?;
        image.size().map(|[w, h]| (w, h))
    })
}

/// The width and height the full-size image of `origin` and `id` was decoded at.
#[cfg(test)]
pub fn full_size(origin: &str, id: u64) -> Option<(u32, u32)> {
    FULL.with(|f| {
        let f = f.borrow();
        let (k, image) = f.as_ref()?;
        (k.0 == origin && k.1 == id).then(|| image.size()).flatten().map(|[w, h]| (w, h))
    })
}

/// Keeps a tile, then trims the tiles.
fn keep(at: Key, image: Picture) {
    TILES.with(|t| {
        let mut t = t.borrow_mut();
        t.held.retain(|(k, _)| *k != at);
        t.held.push_back((at, image));
    });
    trim();
}

/// Lets go of the oldest tile while the decoded tiles hold more than [`TILE_BYTES`]. One that is
/// let go is asked for again when it next nears the screen. It runs as a tile is kept and as each
/// read lands: an image still being read holds no bytes yet.
fn trim() {
    TILES.with(|t| {
        let mut t = t.borrow_mut();
        let mut bytes: usize = t.held.iter().map(|(_, i)| i.decoded_bytes()).sum();
        while bytes > TILE_BYTES && t.held.len() > 1 {
            let Some((_, old)) = t.held.pop_front() else {
                break;
            };
            bytes -= old.decoded_bytes();
        }
    });
}

/// Reads and decodes image `id` of `origin` for its post, off the UI thread, once. A failed read
/// is tried again when the image next nears the screen.
pub fn want(st: &mut State, origin: &str, id: u64) {
    let at = (origin.to_owned(), id);
    let failed = TILES.with(|t| {
        t.borrow()
            .get(&at)
            .map(|i| i.error().is_some().then(|| i.clone()))
    });
    let failed = match failed {
        // Asked for and not failed: it is read or being read.
        Some(None) => return,
        Some(Some(old)) => Some(old),
        None => None,
    };
    if let Some(image) = fetch(st, &at, TILE_SIDE, failed.as_ref()) {
        keep(at, image);
    }
}

/// Reads and decodes image `id` of `origin` with every pixel it has, for its own screen. A
/// failure is shown there, with Retry, which asks again.
pub fn want_full(st: &mut State, origin: &str, id: u64) {
    let at = (origin.to_owned(), id);
    // The one shown is held until the new one is asked for, so the same image is not read twice.
    let old = FULL.with(|f| f.borrow_mut().take());
    let failed = old.as_ref().filter(|(k, i)| *k == at && i.error().is_some());
    let image = fetch(st, &at, FULL_SIDE, failed.map(|(_, i)| i));
    FULL.with(|f| *f.borrow_mut() = image.map(|i| (at, i)));
}

fn full(origin: &str, id: u64) -> (Option<rune::Pixels>, bool) {
    FULL.with(|f| match &*f.borrow() {
        Some((k, image)) if k.0 == origin && k.1 == id => (ready(image), image.error().is_some()),
        _ => (None, false),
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
            super::icons::back(k),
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
                        glyph(&RETRY, "Retry")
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
        forget(None);
        let cache = ImageCache::new(Arc::new(|| {}));
        let side = 2048;
        let key = |id| ("https://yard.example".to_owned(), id);
        let tile = |id: u64| {
            let image = cache.rgba(side, side, vec![id as u8; side as usize * side as usize * 4]);
            image.wait().unwrap();
            image
        };
        // Rune counts a tile's mips with its pixels: as many as fit, and one more.
        let first = tile(1);
        let n = (TILE_BYTES / first.decoded_bytes()) as u64 + 1;
        keep(key(1), first);
        for id in 2..=n {
            keep(key(id), tile(id));
        }
        // One over the budget: the first is let go, the rest stay.
        assert!(!loaded("https://yard.example", 1));
        assert!((2..=n).all(|id| loaded("https://yard.example", id)));
        assert!(
            TILES.with(|t| t.borrow().get(&key(1)).is_none()),
            "it is asked for again when it nears"
        );
        forget(None);
    }

    #[test]
    fn tiles_still_being_read_are_trimmed_as_each_one_lands() {
        use std::sync::atomic::{AtomicBool, Ordering};
        forget(None);
        let cache = ImageCache::new(Arc::new(|| {}));
        let png: Arc<[u8]> =
            Arc::from(crate::pictures::tests::picture(2048, 2048, false, ::image::ImageFormat::Png));
        // Every read waits on the gate, so each tile is kept while it holds no pixels.
        let gate = Arc::new(AtomicBool::new(false));
        let key = |id| ("https://yard.example".to_owned(), id);
        let n = 8_u64;
        let tiles: Vec<Picture> = (1..=n)
            .map(|id| {
                let (gate, png) = (Arc::clone(&gate), Arc::clone(&png));
                let image = cache.fetch_keyed_scaled(image_id(&key(id)), 2048.0, 1.0, move |_| {
                    while !gate.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    Ok(Arc::clone(&png))
                });
                keep(key(id), image.clone());
                image
            })
            .collect();
        assert_eq!(TILES.with(|t| t.borrow().held.len()), n as usize, "none has bytes to count yet");
        gate.store(true, Ordering::SeqCst);
        for t in &tiles {
            t.wait().unwrap();
        }
        // Rune wakes the app as each lands, and the waker trims.
        trim();
        let held = TILES.with(|t| t.borrow().held.len());
        let bytes: usize =
            TILES.with(|t| t.borrow().held.iter().map(|(_, i)| i.decoded_bytes()).sum());
        assert!(held < n as usize, "the oldest are let go: {held} held");
        assert!(bytes <= TILE_BYTES, "{bytes} bytes held");
        assert!(loaded("https://yard.example", n), "the newest stays");
        assert!(!loaded("https://yard.example", 1));
        forget(None);
    }
}
