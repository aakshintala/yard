//! Files on a post (app.md, ticket 21; console-api.md, Amendment 2026-12-06 (12)), and an image
//! at full size. An image draws in the post at most [`TALL`] points tall and the post's width,
//! several in a wrapping row, its space reserved from its width and height and its pixels read
//! when it nears the screen, held under a budget of memory. A channel's list draws them as small
//! squares instead (`thumb.rs`). A press opens it as a screen of its
//! own, fitted and read with every pixel it has (t-1168, as in Photos): a pinch or a double tap
//! zooms it and a drag pans it once zoomed; at the fitted size a vertical drag on the iPhone
//! carries it with the finger and closes it past [`CLOSE_TRAVEL`] or on a flick; a single tap
//! does nothing and the scroll wheel does not zoom. Esc closes it, and on the Mac so does a
//! press on the backdrop. Any other kind is a row: a sign for its kind, its name and its size.
//! A press on it opens a short Markdown, text, CSV or JSON file on a screen of its own
//! (`text_file.rs`), and any other file in the console's viewer in the system's browser.
//!
//! Pictures are read and decoded by Rune's `ImageCache`, through the app's own fetcher (signed
//! in, as every read is): it runs each read once, off the UI thread, and wakes the window when
//! the pixels are ready. The cache holds an image only while a handle to it lives, so the app
//! keeps the handles: the tiles under [`TILE_BYTES`], and the one full-size image.
//!
//! A role's picture opens on the same screen (`face.rs`).
//!
//! The owner removes a file from a sent post from the post's menu (`remove.rs`).

pub(crate) mod face;
pub(crate) mod remove;
pub(crate) mod thumb;

#[cfg(not(target_os = "linux"))]
use super::icons::SHARE;
use super::icons::{RETRY, glyph};
use crate::ui::Fit as _;
use crate::ui::post_actions::At;
use remove::Removing;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

pub(crate) mod share;

use rune::{
    AppHandle, Color, Drag, El, Image as Picture, ImageCache, ImageError, ImageId, ImageLimits,
    KeyEvent, Live, Phase, PointerPress, Spring, SurfaceFit, Tx, col, el, row, text,
};
#[cfg(target_os = "linux")]
use rune_kit::{Button, ButtonVariant};
use rune_kit::{Kit, Stage, StageZoom};

use super::{Device, Screen, State, attach, mark};
use crate::client::files::{self, File};

/// The tallest an image draws in a post.
pub(crate) const TALL: f32 = 360.0;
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
/// The points a vertical drag on the full-size image travels before its release closes it.
pub(crate) const CLOSE_TRAVEL: f32 = 100.0;
/// A release at least this fast, in points a second, closes it from a shorter drag: a flick.
const CLOSE_FLICK_SPEED: f32 = 600.0;
/// The least travel a flick closes from, so a tap that jitters does not.
const CLOSE_FLICK_MIN: f32 = 16.0;
/// The travel over which the image shrinks and the backdrop fades to their least.
const CLOSE_FADE: f32 = 300.0;
/// How much smaller the image draws at [`CLOSE_FADE`].
const CLOSE_SHRINK: f32 = 0.15;
/// The zoom a double tap goes to from the fitted size, about the tap.
const DOUBLE_TAP_ZOOM: f32 = 2.0;
/// How far the two presses of a double tap may move and still zoom.
const TAP_SLOP: f32 = 4.0;
/// The spring a drag that does not close comes back on.
const SPRING_BACK: Spring = Spring::new(0.3, 0.0);

/// What one drag on the full-size image does, chosen as it starts and kept in `Drag::data`: one
/// drag never both pans and closes (D-1168-1).
const GRIP_NONE: f32 = 0.0;
const GRIP_PAN: f32 = 1.0;
const GRIP_CLOSE: f32 = 2.0;
/// Zoomed and panned to its top edge: down closes, any other way pans, decided on its first move.
const GRIP_EDGE: f32 = 3.0;
/// At the fitted size on the iPhone: a vertical drag closes and any other does nothing, decided
/// on its first move.
const GRIP_FIT: f32 = 4.0;
/// How long the fade that closes the viewer under Reduce Motion lasts, in seconds.
const FADE_OUT: f64 = 0.3;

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
    /// The one image the full-size screen shows, and the original bytes it was decoded from.
    static FULL: RefCell<Option<(Key, Picture, Bytes)>> = const { RefCell::new(None) };
}

/// The original bytes of an image, as its read put them: filled by the fetch, read by Share.
type Bytes = Arc<Mutex<Option<Arc<[u8]>>>>;

/// Forgets every image, as a new state starts, and makes the cache that reads them, which wakes
/// the window through `handle` as each lands. With no handle nothing is read.
pub(crate) fn forget(handle: Option<&AppHandle<State>>) {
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
pub(crate) fn drop_full() {
    FULL.with(|f| *f.borrow_mut() = None);
    face::drop_shown();
}

/// Lets go of the full-size image only when it is image `id` of `origin`: another image shown
/// since, whose read is still in flight, keeps its handle.
pub(crate) fn drop_full_of(origin: &str, id: u64) {
    FULL.with(|f| {
        let mut f = f.borrow_mut();
        if matches!(&*f, Some((k, _, _)) if k.0 == origin && k.1 == id) {
            *f = None;
        }
    });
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
/// `bytes` is filled with the original bytes when the read lands; a cache hit reads nothing, so
/// it stays as it was.
fn fetch(
    st: &State,
    at: &Key,
    side: u32,
    failed: Option<&Picture>,
    bytes: &Bytes,
) -> Option<Picture> {
    let (origin, id) = at.clone();
    let get = Arc::clone(&st.fetch);
    let bytes = Arc::clone(bytes);
    CACHE.with(|c| {
        let c = c.borrow();
        let cache = c.as_ref()?;
        if let Some(old) = failed {
            cache.evict(old.id());
        }
        Some(
            cache.fetch_keyed_scaled(image_id(at), side as f32, 1.0, move |_| {
                files::get(&*get, &origin, id)
                    .map(|b| {
                        let b: Arc<[u8]> = Arc::from(b);
                        if let Ok(mut slot) = bytes.lock() {
                            *slot = Some(Arc::clone(&b));
                        }
                        b
                    })
                    .map_err(|e| ImageError(format!("{e:?}")))
            }),
        )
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
#[cfg(test)]
pub(crate) fn loaded(origin: &str, id: u64) -> bool {
    pixels(origin, id).is_some()
}

/// Whether image `id` of `origin` is read and decoded at full size.
#[cfg(test)]
pub(crate) fn full_loaded(origin: &str, id: u64) -> bool {
    full(origin, id).0.is_some()
}

/// Whether image `id` of `origin` is the full-size image held, read or not yet.
#[cfg(test)]
pub(crate) fn full_held(origin: &str, id: u64) -> bool {
    FULL.with(|f| matches!(&*f.borrow(), Some((k, _, _)) if k.0 == origin && k.1 == id))
}

/// Whether reading image `id` of `origin` at full size failed.
#[cfg(test)]
pub(crate) fn full_failed(origin: &str, id: u64) -> bool {
    full(origin, id).1
}

/// Whether the tile of image `id` of `origin` has been asked for, read or not.
#[cfg(test)]
pub(crate) fn tile_asked(origin: &str, id: u64) -> bool {
    TILES.with(|t| t.borrow().get(&(origin.to_owned(), id)).is_some())
}

/// Whether reading the tile of image `id` of `origin` failed.
#[cfg(test)]
pub(crate) fn tile_failed(origin: &str, id: u64) -> bool {
    TILES.with(|t| {
        t.borrow()
            .get(&(origin.to_owned(), id))
            .is_some_and(|i| i.error().is_some())
    })
}

/// How many tiles are held, and the bytes they have decoded.
#[cfg(test)]
pub(crate) fn held() -> (usize, usize) {
    TILES.with(|t| {
        let t = t.borrow();
        (
            t.held.len(),
            t.held.iter().map(|(_, i)| i.decoded_bytes()).sum(),
        )
    })
}

/// How many held tiles are still being read: each holds no bytes yet, and its landing queues a
/// trim on a later update.
#[cfg(test)]
pub(crate) fn reading() -> usize {
    TILES.with(|t| {
        t.borrow()
            .held
            .iter()
            .filter(|(_, i)| i.size().is_none() && i.error().is_none())
            .count()
    })
}

/// The width and height the tile of image `id` of `origin` was decoded at.
#[cfg(test)]
pub(crate) fn tile_size(origin: &str, id: u64) -> Option<(u32, u32)> {
    TILES.with(|t| {
        let t = t.borrow();
        let image = t.get(&(origin.to_owned(), id))?;
        image.size().map(|[w, h]| (w, h))
    })
}

/// The width and height the full-size image of `origin` and `id` was decoded at.
#[cfg(test)]
pub(crate) fn full_size(origin: &str, id: u64) -> Option<(u32, u32)> {
    FULL.with(|f| {
        let f = f.borrow();
        let (k, image, _) = f.as_ref()?;
        (k.0 == origin && k.1 == id)
            .then(|| image.size())
            .flatten()
            .map(|[w, h]| (w, h))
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
pub(crate) fn want(st: &mut State, origin: &str, id: u64) {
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
    if let Some(image) = fetch(st, &at, TILE_SIDE, failed.as_ref(), &Bytes::default()) {
        keep(at, image);
    }
}

/// Reads and decodes image `id` of `origin` with every pixel it has, for its own screen. A
/// failure is shown there, with Retry, which asks again.
pub(crate) fn want_full(st: &mut State, origin: &str, id: u64) {
    let at = (origin.to_owned(), id);
    // The one shown is held until the new one is asked for, so the same image is not read twice:
    // one read or being read for this image is kept as it is.
    let failed = match FULL.with(|f| f.borrow_mut().take()) {
        Some((k, i, b)) if k == at && i.error().is_none() => {
            FULL.with(|f| *f.borrow_mut() = Some((k, i, b)));
            return;
        }
        Some((k, i, _)) if k == at => Some(i),
        _ => None,
    };
    let bytes = Bytes::default();
    let image = fetch(st, &at, FULL_SIDE, failed.as_ref(), &bytes);
    FULL.with(|f| *f.borrow_mut() = image.map(|i| (at, i, bytes)));
}

fn full(origin: &str, id: u64) -> (Option<rune::Pixels>, bool) {
    FULL.with(|f| match &*f.borrow() {
        Some((k, image, _)) if k.0 == origin && k.1 == id => {
            (ready(image), image.error().is_some())
        }
        _ => (None, false),
    })
}

/// The original bytes of image `id` of `origin` at full size, once it is decoded; `None` while it
/// is read, when it failed, or when it is not the one shown.
pub(super) fn full_bytes(origin: &str, id: u64) -> Option<Arc<[u8]>> {
    FULL.with(|f| match &*f.borrow() {
        Some((k, image, bytes)) if k.0 == origin && k.1 == id && image.size().is_some() => {
            bytes.lock().ok()?.clone()
        }
        _ => None,
    })
}

/// An image at full size, on a screen of its own.
pub(crate) struct Image {
    pub(crate) origin: String,
    pub(crate) id: u64,
    pub(crate) name: String,
    /// The role's picture shown in place of a file; `id` is then 0.
    pub(crate) face: Option<face::Face>,
    natural: [f32; 2],
    pub(crate) zoom: StageZoom,
    dismiss: Dismiss,
    /// When the fade that closes the viewer under Reduce Motion ends, on the frame clock.
    closing: Option<f64>,
}

impl Image {
    /// The screen for a role's picture, titled `name`. Its size comes with its pixels.
    fn of_face(origin: String, name: String, face: face::Face) -> Image {
        Image {
            origin,
            id: 0,
            name,
            face: Some(face),
            natural: [1.0, 1.0],
            zoom: StageZoom::default(),
            dismiss: Dismiss::default(),
            closing: None,
        }
    }
}

/// Where a drag that may close the image has carried it: its offset, its scale and how much of
/// the bar and backdrop still shows. Each draws live, without building the view again.
struct Dismiss {
    offset: Live<[f32; 2]>,
    scale: Live<f32>,
    fade: Live<f32>,
}

impl Default for Dismiss {
    fn default() -> Dismiss {
        Dismiss {
            offset: Live::new([0.0, 0.0]),
            scale: Live::new(1.0),
            fade: Live::new(1.0),
        }
    }
}

impl Dismiss {
    /// Follows a drag `travel` points from its press. Under Reduce Motion the image stays put
    /// and only fades.
    fn follow(&self, travel: [f32; 2], reduced: bool) {
        let p = (travel[1].abs() / CLOSE_FADE).min(1.0);
        if !reduced {
            self.offset.snap(travel);
            self.scale.snap(1.0 - CLOSE_SHRINK * p);
        }
        self.fade.snap(1.0 - p);
    }

    /// Fades out from where the drag left it, the image in place.
    fn fade_out(&self) {
        self.fade.set(0.0);
    }

    /// Springs back from a release at `velocity`.
    fn spring_back(&self, velocity: [f32; 2]) {
        self.offset.set_with_velocity([0.0, 0.0], velocity);
        self.scale.set(1.0);
        self.fade.set(1.0);
    }
}

/// Whether a drag's release closes the image: `travel` the vertical points it moved and `speed`
/// its vertical speed at release in points a second, both signed. Past [`CLOSE_TRAVEL`] it
/// closes either way; a shorter one closes only on a flick the way it moved.
pub(crate) fn closes(travel: f32, speed: f32) -> bool {
    travel.abs() > CLOSE_TRAVEL
        || (travel.abs() >= CLOSE_FLICK_MIN
            && speed.abs() >= CLOSE_FLICK_SPEED
            && speed.signum() == travel.signum())
}

/// Whether a zoomed image is panned as far down as it goes: its top edge shows.
fn at_top(zoom: &StageZoom) -> bool {
    let h = zoom.base_rect()[3];
    let limit = h * (1.0 - 1.0 / zoom.scale()) / 2.0;
    zoom.offset()[1] >= limit - 0.5
}

/// A drag on the full-size image (t-1168, D-1168-1). On the iPhone, one that starts at the fitted
/// size carries the image and closes it on a release that [`closes`]; one that starts zoomed pans,
/// unless the image already shows its top edge and the drag goes down, which closes. On the Mac
/// a drag only pans a zoomed image. A double tap zooms to [`DOUBLE_TAP_ZOOM`] about the tap, or
/// back to the fit; a single tap does nothing.
fn drag(st: &mut State, d: &mut Drag, tx: &mut Tx, phone: bool, reduced: bool) {
    let clock = st.clock;
    let Some(img) = shown(st) else {
        return;
    };
    if img.closing.is_some() {
        return;
    }
    match d.phase {
        Phase::Down => {
            d.data_xy = [0.0, 0.0];
            d.data = match (img.zoom.zoomed(), phone) {
                (false, true) => GRIP_FIT,
                (false, false) => GRIP_NONE,
                (true, true) if at_top(&img.zoom) => GRIP_EDGE,
                (true, _) => GRIP_PAN,
            };
            tx.live_only();
        }
        Phase::Move => {
            if d.data == GRIP_EDGE && d.dy != 0.0 {
                d.data = if d.dy > 0.0 && d.dy >= d.dx.abs() {
                    GRIP_CLOSE
                } else {
                    GRIP_PAN
                };
            }
            if d.data == GRIP_FIT && (d.dx != 0.0 || d.dy != 0.0) {
                d.data = if d.dy.abs() >= d.dx.abs() {
                    GRIP_CLOSE
                } else {
                    GRIP_NONE
                };
            }
            if d.data == GRIP_PAN {
                let delta = [d.dx - d.data_xy[0], d.dy - d.data_xy[1]];
                d.data_xy = [d.dx, d.dy];
                img.zoom.pan_by(delta, tx);
            } else {
                if d.data == GRIP_CLOSE {
                    img.dismiss.follow(travel(d, img.zoom.zoomed()), reduced);
                }
                tx.live_only();
            }
        }
        Phase::Up => {
            let tapped = !d.cancelled() && d.dx.hypot(d.dy) < TAP_SLOP;
            if d.data == GRIP_CLOSE {
                let [vx, vy] = d.velocity();
                let [_, dy] = travel(d, img.zoom.zoomed());
                if !d.cancelled() && !tapped && closes(dy, vy) {
                    if reduced {
                        // Under Reduce Motion the viewer fades out, then closes (`tick`).
                        img.dismiss.fade_out();
                        img.closing = Some(clock + FADE_OUT);
                        tx.live_only();
                    } else {
                        super::back(st);
                    }
                    return;
                }
                img.dismiss.spring_back([vx, vy]);
            }
            if tapped && d.clicks.is_multiple_of(2) {
                if img.zoom.scale() != 1.0 {
                    img.zoom.reset(tx);
                } else {
                    let [x, y, _, _] = img.zoom.rect();
                    img.zoom.zoom_at(DOUBLE_TAP_ZOOM, [x + d.x, y + d.y], tx);
                }
            } else {
                tx.live_only();
            }
        }
    }
}

/// Closes the viewer when its fade under Reduce Motion is over, and asks for a frame at the end.
pub(crate) fn tick(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(img) = shown(st) else {
        return false;
    };
    match img.closing {
        Some(due) if now >= due => {
            img.closing = None;
            super::back(st);
            true
        }
        Some(due) => {
            tx.wake_at(due);
            false
        }
        None => false,
    }
}

/// How far a closing drag has carried the image: a zoomed one only downward, from its top edge.
fn travel(d: &Drag, zoomed: bool) -> [f32; 2] {
    if zoomed {
        [d.dx, d.dy.max(0.0)]
    } else {
        [d.dx, d.dy]
    }
}

/// Opens image `file` of `origin` at full size.
pub(crate) fn open(st: &mut State, origin: String, file: &File) {
    let (w, h) = file.image().unwrap_or((1, 1));
    want_full(st, &origin, file.id);
    super::places::cover(st);
    super::push(
        st,
        Screen::Image(Image {
            origin,
            id: file.id,
            name: file.name.clone(),
            face: None,
            natural: [w as f32, h as f32],
            zoom: StageZoom::default(),
            dismiss: Dismiss::default(),
            closing: None,
        }),
    );
}

/// The image drawn on top, if it is.
fn shown(st: &mut State) -> Option<&mut Image> {
    let top = *st.nav.top();
    st.screens.iter_mut().find_map(|(i, s)| match s {
        Screen::Image(img) if *i == top => Some(img),
        _ => None,
    })
}

/// The zoom of the image drawn, or a spare when it has closed under a gesture.
fn zoom(st: &mut State) -> &mut StageZoom {
    let top = *st.nav.top();
    let State {
        screens,
        spare_zoom,
        ..
    } = st;
    screens
        .iter_mut()
        .find_map(|(i, s)| match s {
            Screen::Image(img) if *i == top => Some(&mut img.zoom),
            _ => None,
        })
        .unwrap_or(spare_zoom)
}

pub(crate) fn view(i: &Image, k: &Kit, back: bool, device: &Device) -> El {
    // Tall enough for Back at a large text size, which the kit grows with the text.
    let bar_h = BAR.max(k.text_size(24.0));
    let mut bar = row()
        .key("image-bar")
        .live_opacity(&i.dismiss.fade)
        .w_full()
        .h(bar_h + device.band)
        .pt(device.band)
        .pl(16.0 + device.controls)
        .pr(16.0)
        .gap(8.0)
        .center_y();
    let (pixels, failed) = match &i.face {
        Some(f) => face::full(&i.origin, f),
        None => full(&i.origin, i.id),
    };
    // A role's picture shows the mark's small one, enlarged, until the full one is here.
    let small = i
        .face
        .as_ref()
        .filter(|_| pixels.is_none())
        .and_then(|f| mark::picture(&f.drawn));
    if back {
        bar = bar.child(super::icons::back(k));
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
    // Share is absent when the read failed; while it reads it is drawn and disabled. Its
    // original bytes are the read's own, so nothing is read again to share them.
    if !failed {
        let (origin, id, name, face) = (i.origin.clone(), i.id, i.name.clone(), i.face.clone());
        let press = move |st: &mut State, tx: &mut Tx| match &face {
            Some(face) => share::press_face(st, &origin, face, &name, tx),
            None => share::press(st, &origin, id, &name, tx),
        };
        #[cfg(target_os = "linux")]
        let button = Button::new("Save a copy…")
            .variant(ButtonVariant::Ghost)
            .disabled(pixels.is_none())
            .on_press(press)
            .build(k)
            .min_h(44.0);
        #[cfg(not(target_os = "linux"))]
        let button = glyph(&SHARE, "Share")
            .disabled(pixels.is_none())
            .on_press(press)
            .build(k);
        bar = bar.child(button.key("image-share"));
    }
    // The stage is what the stack leaves under the bar: under 900 points the bottom bar keeps its
    // room clear (`bar::CLEAR`) on this screen too, so the picture fits that height at every text
    // size. From 900 points the image has no bar (layout.rs, `narrow`), so it takes that height.
    let clear = if device.pane[0] >= super::WIDE {
        0.0
    } else {
        super::bar::CLEAR
    };
    let mut size = [
        device.pane[0],
        (device.pane[1] - bar_h - device.band - clear).max(0.0),
    ];
    let retry = || {
        let (origin, id, face) = (i.origin.clone(), i.id, i.face.clone());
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
                    .on_press(move |st: &mut State| match &face {
                        Some(face) => face::want(st, &origin, face),
                        None => want_full(st, &origin, id),
                    })
                    .build(k)
                    .key("image-retry"),
            )
    };
    // With the small picture kept after a failed read, the line and Retry go under it.
    let under = (failed && small.is_some()).then(|| {
        let h = 2.0 * bar_h + 16.0;
        size[1] = (size[1] - h).max(0.0);
        el().w_full().h(h).center().child(retry())
    });
    // The full picture's own size; the small one is fitted as a picture of the largest would be.
    let natural = match (&pixels, &small) {
        (Some(p), _) if i.face.is_some() => {
            let (w, h) = p.size();
            [w as f32, h as f32]
        }
        (None, Some(p)) => {
            let (w, h) = p.size();
            let up = crate::pictures::MAX_SIDE as f32 / w.max(h).max(1) as f32;
            [w as f32 * up, h as f32 * up]
        }
        _ => i.natural,
    };
    let body = match pixels.or(small) {
        Some(p) => {
            // The pixels take the image's presses themselves, ahead of the stage's own drag
            // (whose single click zooms), and draw where a closing drag carries them.
            let (phone, reduced) = (device.phone, device.reduced_motion);
            let mut pixels = el()
                .key("image-pixels")
                .w_full()
                .h_full()
                .pixels_fit(&p, SurfaceFit::Fill)
                .live_offset(i.dismiss.offset.smooth(SPRING_BACK))
                .live_scale(i.dismiss.scale.smooth(SPRING_BACK))
                .on_drag(move |st: &mut State, d: &mut Drag, tx: &mut Tx| {
                    drag(st, d, tx, phone, reduced)
                });
            if reduced {
                pixels = pixels.live_opacity(i.dismiss.fade.smooth(SPRING_BACK));
            }
            let image = el()
                .key("image-full")
                .role("image")
                .label(i.name.clone())
                .child(pixels);
            // The backdrop is drawn under the stage, so that it fades as a drag carries the image.
            let backdrop = el()
                .fill(k.c.layer_01)
                .live_opacity(i.dismiss.fade.smooth(SPRING_BACK))
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
            let stage = el()
                .key("image-stage")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(backdrop)
                .child(
                    Stage::new(zoom, natural, image)
                        .backdrop_fill(Color::TRANSPARENT)
                        .build(&i.zoom, k, size),
                );
            match under {
                Some(under) => col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .child(stage)
                    .child(under),
                None => stage,
            }
        }
        None if failed => el()
            .key("image-stage")
            .w_full()
            .grow(1.0)
            .center()
            .child(retry()),
        None => el().key("image-stage").w_full().grow(1.0).center().child(
            text("Loading")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .key("image-loading"),
        ),
    };
    // On the Mac a press on the backdrop closes, whatever the stage shows, so the backdrop is a
    // control and needs a name.
    let body = if device.phone {
        body
    } else {
        body.label("Close image")
            .on_background_press(|st: &mut State| super::back(st))
    };
    // Esc, and VoiceOver's escape gesture, which reaches the app as Esc.
    col()
        .key("image")
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .on_escape(|st: &mut State, _: &mut Tx| super::back(st))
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
fn tile(origin: &str, at: At, f: &File, w: u32, h: u32, k: &Kit) -> El {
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
        .focusable(true)
        .label(f.name.clone())
        .on_visible(move |st: &mut State, on: bool, _: &mut Tx| {
            if on {
                want(st, &seen, id);
            }
        })
        .on_press(move |st: &mut State| open(st, opens.clone(), &file));
    out = removable(out, origin, at, f);
    if let Some(p) = pixels(origin, id) {
        out = out.pixels_fit(&p, SurfaceFit::Fill);
    }
    out
}

/// `out`, a picture of file `f`, with what offers its removal: the press that opens the post's
/// menu, the menu key, and VoiceOver's "Remove file".
fn removable(out: El, origin: &str, at: At, f: &File) -> El {
    let removing = Removing {
        origin: origin.to_owned(),
        thread: at.thread,
        file: f.id,
        name: f.name.clone(),
    };
    let (pressed, asked, keyed) = (removing.clone(), removing.clone(), removing);
    out.on_secondary_press(move |st: &mut State, p: PointerPress, _: &mut Tx| {
        remove::press(st, at, pressed.clone(), [p.x, p.y]);
    })
    .on_key(move |st: &mut State, ev: &KeyEvent, _: &mut Tx| {
        if remove::is_menu_key(ev) {
            remove::focused(st, at, keyed.clone());
        }
        false
    })
    .a11y_action(
        "remove-file",
        "Remove file",
        move |st: &mut State, _: &mut Tx| {
            remove::ask(st, asked.clone());
        },
    )
}

/// A file that is not drawn: its kind, its name and its size, opening the viewer; or the line
/// that it was removed or is missing.
fn file_row(origin: &str, at: At, f: &File, k: &Kit) -> El {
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
    let (file, origin) = (f.clone(), origin.to_owned());
    let removing = Removing {
        origin: origin.clone(),
        thread: at.thread,
        file: f.id,
        name: f.name.clone(),
    };
    let (pressed, asked, keyed) = (removing.clone(), removing.clone(), removing);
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
        .focusable(true)
        .label(format!("{}, {}", f.name, attach::size(f.size)))
        .on_press(move |st: &mut State, tx: &mut Tx| {
            if file.reads_in_app() {
                super::text_file::open(st, origin.clone(), &file);
            } else {
                crate::platform::open_url(st, tx, &url);
            }
        })
        .on_secondary_press(move |st: &mut State, p: PointerPress, _: &mut Tx| {
            remove::press(st, at, pressed.clone(), [p.x, p.y]);
        })
        .on_key(move |st: &mut State, ev: &KeyEvent, _: &mut Tx| {
            if remove::is_menu_key(ev) {
                remove::focused(st, at, keyed.clone());
            }
            false
        })
        .a11y_action(
            "remove-file",
            "Remove file",
            move |st: &mut State, _: &mut Tx| {
                remove::ask(st, asked.clone());
            },
        )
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
pub(crate) fn has_tile(list: &[File]) -> bool {
    list.iter()
        .any(|f| f.image().is_some() && !f.removed && !f.missing)
}

/// The files on a post: its images in a wrapping row, then a row for each other file.
pub(crate) fn on_post(origin: &str, at: At, list: &[File], k: &Kit) -> Option<El> {
    if list.is_empty() {
        return None;
    }
    let mut images = row().w_full().min_w(0.0).flex_wrap().items_start().gap(6.0);
    let mut drawn = false;
    let mut out = col().w_full().min_w(0.0).gap(6.0);
    for f in list {
        match f.image() {
            Some((w, h)) if !f.removed && !f.missing => {
                images = images.child(tile(origin, at, f, w, h, k));
                drawn = true;
            }
            _ => out = out.child(file_row(origin, at, f, k)),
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
    use crate::fixtures::Fake;
    use crate::ui::thread::tests::{image_open, opened, with_files};
    use crate::ui_tests::{PHONE, WIDE, element, has, read, rect, until};
    use rune::{Key, KeyEvent, Runtime, TouchPhase};

    #[test]
    fn a_release_closes_past_100_points_or_on_a_flick_the_way_it_moved() {
        assert!(!closes(0.0, 0.0));
        assert!(!closes(CLOSE_TRAVEL, 0.0), "100 points is not past it");
        assert!(closes(CLOSE_TRAVEL + 1.0, 0.0));
        assert!(closes(-(CLOSE_TRAVEL + 1.0), 0.0), "up closes as down does");
        assert!(closes(40.0, 800.0), "a flick closes a short drag");
        assert!(closes(-40.0, -800.0));
        assert!(!closes(40.0, -800.0), "a flick back the other way does not");
        assert!(!closes(40.0, 300.0), "a slow short drag springs back");
        assert!(!closes(4.0, 2000.0), "a tap that jitters does not");
    }

    fn open_on(size: (f32, f32)) -> Runtime<State> {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, size, 500);
        image_open(&mut rt);
        rt
    }

    #[test]
    fn wide_image_has_no_bottom_bar() {
        let rt = open_on((900.0, 720.0));
        assert!(
            !has(&rt, "home-bar"),
            "wide image must not show the phone bottom bar"
        );
    }

    #[test]
    fn under_900_points_a_full_size_image_keeps_the_bottom_bar() {
        let rt = open_on((899.0, 720.0));
        assert!(
            has(&rt, "home-bar"),
            "under 900 the bar is drawn over the image's screen"
        );
    }

    #[test]
    fn from_900_points_no_image_from_a_rail_thread_a_channel_or_a_shelf_has_the_bottom_bar() {
        for size in [(900.0, 720.0), (1200.0, 800.0)] {
            // A thread in the rail, beside its channel.
            let rt = open_on(size);
            assert!(!has(&rt, "home-bar"), "rail thread at {size:?}");

            // A channel: a role's page, whose thread holds the image.
            let fake = Arc::new(Fake::console());
            crate::ui::channel::files_tests::serve_root_files(&fake, |_| {});
            fake.file(
                5,
                &crate::pictures::tests::picture(600, 800, false, ::image::ImageFormat::Png),
            );
            let mut rt = crate::ui::channel::files_tests::coordinator(&fake, size);
            crate::ui_tests::tap(&mut rt, "file-5");
            until(&mut rt, |st| matches!(st.top(), Screen::Image(_)));
            until(&mut rt, |_| full_loaded(crate::ui_tests::KEPT, 5));
            assert!(!has(&rt, "home-bar"), "channel image at {size:?}");

            // The shelf, opened from a channel's header (a work channel, not a role page): an
            // image pushed over it.
            let fake = Arc::new(Fake::console());
            fake.file(
                5,
                &crate::pictures::tests::picture(600, 800, false, ::image::ImageFormat::Png),
            );
            let mut rt =
                crate::ui_tests::runtime(&fake, crate::ui_tests::kept(crate::ui_tests::KEPT), size);
            rt.update(|st, _| crate::ui::home::refresh(st));
            until(&mut rt, crate::ui_tests::home_settled);
            crate::ui_tests::tap(&mut rt, "channel-identities");
            until(&mut rt, |st| {
                st.open()
                    .any(|s| matches!(s, Screen::Channel(c) if c.nav.is_some()))
            });
            crate::ui_tests::tap(&mut rt, "channel-shelf");
            rt.frame(1.0 / 60.0);
            let file: File = serde_json::from_value(serde_json::json!({
                "id": 5, "name": "a.png", "kind": "png", "size": 300,
                "width": 600, "height": 800, "removed": false, "missing": false,
            }))
            .unwrap();
            rt.update(move |st, _| super::open(st, crate::ui_tests::KEPT.into(), &file));
            until(&mut rt, |_| full_loaded(crate::ui_tests::KEPT, 5));
            assert!(!has(&rt, "home-bar"), "shelf image at {size:?}");
        }
    }

    #[test]
    fn resizing_across_900_points_adds_or_removes_the_bar_and_the_image_keeps_its_place() {
        let mut rt = open_on((899.0, 720.0));
        assert!(has(&rt, "home-bar"));
        let under = rect(&rt, "image-stage")[3];
        rt.set_viewport((900.0, 720.0), 2.0);
        frames(&mut rt, 30);
        assert!(!has(&rt, "home-bar"), "from 900 the bar goes");
        assert!(
            read(
                &mut rt,
                |st| matches!(st.top(), Screen::Image(i) if i.id == 7)
            ),
            "the image is still the top screen"
        );
        assert!(
            rect(&rt, "image-stage")[3] >= under + crate::ui::bar::CLEAR - 0.5,
            "the picture takes the bar's height"
        );
        rt.set_viewport((899.0, 720.0), 2.0);
        frames(&mut rt, 30);
        assert!(has(&rt, "home-bar"), "under 900 the bar is back");
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Image(i) if i.id == 7)
        ));
    }

    fn frames(rt: &mut Runtime<State>, n: usize) {
        for _ in 0..n {
            rt.frame(1.0 / 60.0);
        }
    }

    fn open(rt: &mut Runtime<State>) -> bool {
        read(rt, |st| matches!(st.top(), Screen::Image(_)))
    }

    fn closed(rt: &mut Runtime<State>) {
        until(rt, |st| matches!(st.top(), Screen::Thread(_)));
    }

    fn zoomed(rt: &mut Runtime<State>) -> bool {
        read(
            rt,
            |st| matches!(st.top(), Screen::Image(i) if i.zoom.zoomed()),
        )
    }

    fn middle(rt: &Runtime<State>) -> (f32, f32) {
        let [x, y, w, h] = rect(rt, "image-full");
        (x + w / 2.0, y + h / 2.0)
    }

    /// Where the pixels draw, a closing drag's offset included.
    fn drawn(rt: &Runtime<State>) -> [f32; 4] {
        element(rt, "image-pixels")
            .expect("the pixels are drawn")
            .visible
    }

    /// A finger from `at` that moves `by` points in ten steps over `secs`, then lifts.
    fn drag_by(rt: &mut Runtime<State>, at: (f32, f32), by: (f32, f32), secs: f64) {
        let (x, y) = at;
        let step = secs / 10.0;
        rt.touch(1, TouchPhase::Started, x, y, 0.0);
        for i in 1..=10 {
            let f = i as f32 / 10.0;
            rt.touch(
                1,
                TouchPhase::Moved,
                x + by.0 * f,
                y + by.1 * f,
                step * i as f64,
            );
            rt.frame(step);
        }
        rt.touch(1, TouchPhase::Ended, x + by.0, y + by.1, secs + step);
        rt.frame(step);
    }

    /// A finger from `at` that moves `dy` points down in ten steps over `secs`, then lifts.
    fn swipe(rt: &mut Runtime<State>, at: (f32, f32), dy: f32, secs: f64) {
        drag_by(rt, at, (0.0, dy), secs);
    }

    /// Two taps at `at`, the first at `t` seconds.
    fn double_tap(rt: &mut Runtime<State>, at: (f32, f32), t: f64) {
        let (x, y) = at;
        rt.touch(1, TouchPhase::Started, x, y, t);
        rt.touch(1, TouchPhase::Ended, x, y, t + 0.05);
        rt.frame(0.05);
        rt.touch(1, TouchPhase::Started, x, y, t + 0.15);
        rt.touch(1, TouchPhase::Ended, x, y, t + 0.2);
        frames(rt, 10);
    }

    #[test]
    fn a_drag_down_past_100_points_at_the_fitted_size_closes_the_image() {
        let mut rt = open_on(PHONE);
        let at = middle(&rt);
        swipe(&mut rt, at, 160.0, 1.0);
        closed(&mut rt);
    }

    #[test]
    fn a_drag_up_closes_it_too() {
        let mut rt = open_on(PHONE);
        let at = middle(&rt);
        swipe(&mut rt, at, -160.0, 1.0);
        closed(&mut rt);
    }

    #[test]
    fn a_short_slow_drag_carries_the_image_and_springs_back() {
        let mut rt = open_on(PHONE);
        let at = middle(&rt);
        let rest = drawn(&rt);
        rt.touch(1, TouchPhase::Started, at.0, at.1, 0.0);
        for i in 1..=10 {
            rt.touch(
                1,
                TouchPhase::Moved,
                at.0,
                at.1 + 6.0 * i as f32,
                0.1 * i as f64,
            );
            rt.frame(0.1);
        }
        let held = drawn(&rt);
        assert!(
            held[1] > rest[1] + 30.0,
            "the image follows the finger: {rest:?} to {held:?}"
        );
        assert!(held[2] < rest[2], "and shrinks: {rest:?} to {held:?}");
        rt.touch(1, TouchPhase::Ended, at.0, at.1 + 60.0, 1.1);
        frames(&mut rt, 60);
        assert!(open(&mut rt), "60 points springs back");
        let back = drawn(&rt);
        assert!(
            (back[1] - rest[1]).abs() < 0.5 && (back[2] - rest[2]).abs() < 0.5,
            "{rest:?} to {back:?}"
        );
    }

    #[test]
    fn a_fast_flick_closes_from_a_short_drag() {
        let mut rt = open_on(PHONE);
        let at = middle(&rt);
        swipe(&mut rt, at, 60.0, 0.05);
        closed(&mut rt);
    }

    #[test]
    fn a_single_tap_does_nothing_and_a_double_tap_zooms_and_fits() {
        let mut rt = open_on(PHONE);
        let at = middle(&rt);
        rt.touch(1, TouchPhase::Started, at.0, at.1, 0.0);
        rt.touch(1, TouchPhase::Ended, at.0, at.1, 0.05);
        frames(&mut rt, 30);
        assert!(!zoomed(&mut rt), "a single tap does not zoom");
        assert!(open(&mut rt), "nor close");
        double_tap(&mut rt, at, 10.0);
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Image(i) if i.zoom.scale() == DOUBLE_TAP_ZOOM)
        ));
        double_tap(&mut rt, at, 20.0);
        assert!(!zoomed(&mut rt), "a second double tap fits it");
    }

    #[test]
    fn a_double_tap_zooms_about_the_tap_and_keeps_its_image_point_under_the_finger() {
        let mut rt = open_on(PHONE);
        let [x, y, w, h] = rect(&rt, "image-full");
        let tap = (x + w * 0.8, y + h * 0.3);
        double_tap(&mut rt, tap, 10.0);
        assert!(zoomed(&mut rt));
        let [x2, y2, w2, h2] = rect(&rt, "image-full");
        assert!((w2 / w - DOUBLE_TAP_ZOOM).abs() < 0.01, "{w} to {w2}");
        let (fx, fy) = ((tap.0 - x2) / w2, (tap.1 - y2) / h2);
        assert!(
            (fx - 0.8).abs() < 0.01 && (fy - 0.3).abs() < 0.01,
            "the tapped point moved to {fx}, {fy}"
        );
    }

    #[test]
    fn a_drag_on_a_zoomed_image_pans_and_one_from_its_top_edge_closes() {
        let mut rt = open_on(PHONE);
        let at = middle(&rt);
        double_tap(&mut rt, at, 10.0);
        assert!(zoomed(&mut rt));
        let before = rect(&rt, "image-full");
        swipe(&mut rt, at, 300.0, 1.0);
        frames(&mut rt, 30);
        assert!(
            open(&mut rt),
            "a drag that starts below the top edge pans and never closes"
        );
        let after = rect(&rt, "image-full");
        assert!(
            after[1] > before[1] + 50.0,
            "it pans: {before:?} to {after:?}"
        );
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Image(i) if at_top(&i.zoom))
        ));
        swipe(&mut rt, at, -60.0, 1.0);
        frames(&mut rt, 30);
        assert!(open(&mut rt), "from the top edge, up pans");
        swipe(&mut rt, at, 300.0, 1.0);
        frames(&mut rt, 30);
        assert!(open(&mut rt));
        swipe(&mut rt, at, 160.0, 1.0);
        closed(&mut rt);
    }

    #[test]
    fn a_mostly_sideways_drag_at_the_fitted_size_does_not_close_or_carry_the_image() {
        let mut rt = open_on(PHONE);
        let at = middle(&rt);
        let rest = drawn(&rt);
        drag_by(&mut rt, at, (300.0, 110.0), 1.0);
        frames(&mut rt, 60);
        assert!(
            open(&mut rt),
            "110 points down, 300 across, is not a closing drag"
        );
        assert_eq!(drawn(&rt), rest, "and it carries nothing");
        drag_by(&mut rt, at, (-300.0, -110.0), 1.0);
        frames(&mut rt, 60);
        assert!(open(&mut rt));
        swipe(&mut rt, at, 160.0, 1.0);
        closed(&mut rt);
    }

    #[test]
    fn under_reduce_motion_the_image_fades_in_place_then_closes_and_the_drag_still_works() {
        let mut rt = open_on(PHONE);
        rt.set_system_reduced_motion(true);
        frames(&mut rt, 5);
        let at = middle(&rt);
        let rest = drawn(&rt);
        assert!((element(&rt, "image-pixels").unwrap().opacity - 1.0).abs() < 0.01);
        rt.touch(1, TouchPhase::Started, at.0, at.1, 0.0);
        for i in 1..=10 {
            rt.touch(
                1,
                TouchPhase::Moved,
                at.0,
                at.1 + 16.0 * i as f32,
                0.1 * i as f64,
            );
            rt.frame(0.1);
        }
        assert_eq!(drawn(&rt), rest, "the image stays put");
        let held = element(&rt, "image-pixels").unwrap().opacity;
        assert!(held < 0.6, "it fades with the drag: {held}");
        rt.touch(1, TouchPhase::Ended, at.0, at.1 + 160.0, 1.1);
        frames(&mut rt, 3);
        assert!(open(&mut rt), "the release fades before it closes");
        let fading = element(&rt, "image-pixels").unwrap().opacity;
        assert!(
            fading < held,
            "the image goes on fading: {held} to {fading}"
        );
        assert!(
            element(&rt, "image-bar").unwrap().opacity < held,
            "and so does the bar"
        );
        assert_eq!(drawn(&rt), rest, "in place");
        closed(&mut rt);
    }

    #[test]
    fn under_reduce_motion_a_short_drag_springs_back_to_full_opacity() {
        let mut rt = open_on(PHONE);
        rt.set_system_reduced_motion(true);
        frames(&mut rt, 5);
        let at = middle(&rt);
        rt.touch(1, TouchPhase::Started, at.0, at.1, 0.0);
        for i in 1..=10 {
            rt.touch(
                1,
                TouchPhase::Moved,
                at.0,
                at.1 + 6.0 * i as f32,
                0.1 * i as f64,
            );
            rt.frame(0.1);
        }
        assert!(element(&rt, "image-pixels").unwrap().opacity < 0.95);
        rt.touch(1, TouchPhase::Ended, at.0, at.1 + 60.0, 1.1);
        frames(&mut rt, 90);
        assert!(open(&mut rt));
        assert!((element(&rt, "image-pixels").unwrap().opacity - 1.0).abs() < 0.01);
    }

    #[test]
    fn on_the_mac_esc_closes_the_image() {
        let mut rt = open_on(WIDE);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        });
        closed(&mut rt);
    }

    #[test]
    fn on_the_mac_a_press_on_the_backdrop_closes_the_image_and_one_on_it_does_not() {
        let mut rt = open_on(WIDE);
        let (x, y) = middle(&rt);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        frames(&mut rt, 30);
        assert!(open(&mut rt), "a press on the image leaves it open");
        assert!(!zoomed(&mut rt), "and does not zoom it");
        let [sx, sy, _, _] = rect(&rt, "image-stage");
        let full = rect(&rt, "image-full");
        assert!(full[1] > sy + 8.0, "room above the image: {full:?}");
        rt.pointer_down(sx + 8.0, sy + 4.0);
        rt.pointer_up(sx + 8.0, sy + 4.0);
        closed(&mut rt);
        frames(&mut rt, 30);
        assert!(!has(&rt, "image"));
    }

    #[test]
    fn on_the_mac_a_press_on_the_backdrop_closes_while_the_image_loads_and_after_it_fails() {
        for loading in [false, true] {
            let fake = Arc::new(Fake::console());
            with_files(&fake);
            let mut rt = opened(&fake, WIDE, 500);
            // The fake holds no bytes for file 12: the read fails, as it does offline.
            crate::ui_tests::tap(&mut rt, "file-12");
            until(&mut rt, |_| full_failed(crate::ui_tests::KEPT, 12));
            if loading {
                rt.update(|_, _| drop_full());
            }
            frames(&mut rt, 5);
            assert!(has(
                &rt,
                if loading {
                    "image-loading"
                } else {
                    "image-failed"
                }
            ));
            let [sx, sy, _, _] = rect(&rt, "image-stage");
            rt.pointer_down(sx + 8.0, sy + 4.0);
            rt.pointer_up(sx + 8.0, sy + 4.0);
            closed(&mut rt);
        }
    }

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
            let image = cache.rgba(
                side,
                side,
                vec![id as u8; side as usize * side as usize * 4],
            );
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
        let png: Arc<[u8]> = Arc::from(crate::pictures::tests::picture(
            2048,
            2048,
            false,
            ::image::ImageFormat::Png,
        ));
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
        assert_eq!(
            TILES.with(|t| t.borrow().held.len()),
            n as usize,
            "none has bytes to count yet"
        );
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
