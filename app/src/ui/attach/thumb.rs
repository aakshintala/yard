//! An attached image's chip (app.md, Files on a post in the app; t-1162): a square
//! [`SIDE`] points a side with rounded corners, the image filling it and cropped to fit, drawn
//! from the file's copy on the device through Rune's `ImageCache` (the cache `image` makes).
//! Upload progress and Retry draw over it, and the remove control sits on its top-right corner.
//! An image the decoder cannot read (a HEIC it does not know, a corrupt file, a restored draft
//! whose copy is gone) keeps the grey chip with its name (D-1162-1).
//!
//! The decoded thumbnails are held here, by the name of their copy, while the cache holds an
//! image only as long as a handle to it lives.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::{El, Image as Picture, ImageError, ImageId, SurfaceFit, el, text};
use rune_kit::{IconButton, IconButtonVariant, Kit};

use super::{Attached, State, Target, remove, send};
use crate::ui::Fit as _;
use crate::ui::icons::{CLOSE, RETRY, TARGET, mark};

/// The side of an image's chip, in points.
pub(crate) const SIDE: f32 = 56.0;
/// The longest side a thumbnail is decoded at: [`SIDE`] at three pixels to the point.
const DECODE_SIDE: f32 = SIDE * 3.0;
/// The most thumbnails held: the files of a few drafts.
const HELD_MOST: usize = 32;
/// How far the remove control's circle reaches past the square, so it sits on the corner.
const OVER: f32 = 10.0;

/// The kinds drawn as a thumbnail, by the name's extension.
const KINDS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "heic", "heif"];

thread_local! {
    /// The folder the copies are kept in, set as a state starts.
    static DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static HELD: RefCell<VecDeque<(String, Picture)>> = const { RefCell::new(VecDeque::new()) };
}

/// Forgets the thumbnails, as a new state starts with its copies kept in `dir`.
pub(crate) fn start(dir: Option<PathBuf>) {
    DIR.with(|d| *d.borrow_mut() = dir);
    HELD.with(|h| h.borrow_mut().clear());
}

/// Whether a file of this name is drawn as a thumbnail: PNG, JPEG, GIF, WebP or HEIC.
pub(crate) fn is_image(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| KINDS.iter().any(|k| k.eq_ignore_ascii_case(ext)))
}

/// Where a thumbnail stands.
pub(crate) enum Thumb {
    /// Being read and decoded: the square draws empty until it lands.
    Reading,
    Ready(rune::Pixels),
    /// It cannot be drawn: the chip with the name.
    Not,
}

/// The cache's key for the copy `kept` in `dir`.
fn image_id(dir: Option<&Path>, kept: &str) -> ImageId {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(b"attached\0");
    ctx.update(
        dir.map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default()
            .as_bytes(),
    );
    ctx.update(&[0]);
    ctx.update(kept.as_bytes());
    let mut id = [0; 32];
    id.copy_from_slice(ctx.finish().as_ref());
    id
}

/// The thumbnail of `a`, asked of the cache the first time.
pub(crate) fn of(a: &Attached) -> Thumb {
    if !is_image(&a.name) {
        return Thumb::Not;
    }
    let held = HELD.with(|h| {
        h.borrow()
            .iter()
            .find(|(k, _)| *k == a.kept)
            .map(|(_, p)| p.clone())
    });
    let picture = match held {
        Some(p) => p,
        None => {
            let dir = DIR.with(|d| d.borrow().clone());
            let id = image_id(dir.as_deref(), &a.kept);
            let (bytes, kept) = (a.bytes.clone(), a.kept.clone());
            let asked = super::super::image::with_cache(|cache| {
                cache.fetch_keyed_scaled(id, DECODE_SIDE, 1.0, move |_| match &bytes {
                    Some(b) => Ok(Arc::from(b.as_slice())),
                    None => dir
                        .as_deref()
                        .and_then(|d| std::fs::read(d.join(&kept)).ok())
                        .map(Arc::from)
                        .ok_or_else(|| ImageError("the copy is gone".into())),
                })
            });
            // With no cache (no window to wake) nothing is read: the name shows.
            let Some(p) = asked else {
                return Thumb::Not;
            };
            HELD.with(|h| {
                let mut h = h.borrow_mut();
                h.push_back((a.kept.clone(), p.clone()));
                while h.len() > HELD_MOST {
                    h.pop_front();
                }
            });
            p
        }
    };
    if picture.error().is_some() {
        Thumb::Not
    } else if picture.size().is_some() {
        Thumb::Ready(picture.pixels().clone())
    } else {
        Thumb::Reading
    }
}

/// A control drawn as a filled circle `side` points across holding `svg`, in a target of
/// [`TARGET`] points; its circle is pinned to the target's top-right corner when `corner`.
fn round(svg: &'static rune::Icon, name: String, side: f32, corner: bool, k: &Kit) -> IconButton {
    let (fill, ink, edge) = (k.c.bg_deep, k.c.text_base, k.c.border_muted);
    IconButton::from_el_with(move |_| {
        let circle = el()
            .w(side)
            .h(side)
            .radius(side / 2.0)
            .fill(fill)
            .border(1.0, edge)
            .center()
            .child(mark(svg, side * 0.6, ink));
        if corner {
            el().w(TARGET)
                .h(TARGET)
                .child(circle.pin(None, Some(0.0), Some(0.0), None))
        } else {
            circle
        }
    })
    .variant(IconButtonVariant::Ghost)
    .side(TARGET)
    .help(name)
}

/// The chip of image `a`, the `i`th of `to`'s files: the thumbnail `pixels` (none while it is
/// read), with `status` over its foot while it uploads or failed, Retry over it when it failed
/// and the box is not sending, and the remove control on its corner.
#[allow(clippy::too_many_arguments)]
pub(crate) fn chip(
    a: &Attached,
    i: usize,
    to: Target,
    pixels: Option<&rune::Pixels>,
    status: Option<String>,
    failed: bool,
    sending: bool,
    k: &Kit,
) -> El {
    let mut square = el()
        .key(format!("chip-thumb-{i}"))
        .w(SIDE)
        .h(SIDE)
        .radius(8.0)
        .clip_soft(8.0)
        .fill(k.c.bg_deep)
        .border(
            1.0,
            if failed {
                k.c.danger.fg
            } else {
                k.c.border_muted
            },
        )
        .role("image")
        .label(format!("Image, {}", a.name))
        .help(a.name.clone());
    if let Some(p) = pixels {
        square = square.pixels_fit(p, SurfaceFit::Fill);
    }
    if let Some(line) = status {
        let line = text(line)
            .font(k.ty.text_xsmall)
            .color(k.c.text_base)
            .px(4.0)
            .fill(k.c.bg_deep.alpha(0.85));
        // Progress is a short line in a narrow square: it wraps, so its percentage always shows.
        // A failure's reason is long and gives way to Retry: it truncates.
        let line = if failed { line.fit(k) } else { line.wrap() };
        square = square.child(line.key(format!("chip-status-{i}")).pin(
            Some(0.0),
            None,
            Some(0.0),
            Some(0.0),
        ));
    }
    // The square sits OVER below the top and left of the right edge, room for the corner control.
    let mut out = el()
        .key(format!("chip-{i}"))
        .w(SIDE + OVER)
        .h(SIDE + OVER)
        .child(square.pin(Some(0.0), None, None, Some(0.0)));
    if !sending {
        let kept = a.kept.clone();
        out = out.child(
            round(&CLOSE, format!("Remove {}", a.name), 2.0 * OVER, true, k)
                .on_press(move |st: &mut State| remove(st, to, &kept))
                .build(k)
                .key(format!("chip-remove-{i}"))
                .pin(None, Some(0.0), Some(0.0), None),
        );
    }
    // Retry is drawn last: where its target and the remove control's overlap, a press retries.
    if failed && !sending {
        out = out.child(
            round(&RETRY, "Retry".into(), 28.0, false, k)
                .on_press(move |st: &mut State| send(st, to))
                .build(k)
                .key(format!("chip-retry-{i}"))
                .pin(
                    Some((SIDE - TARGET) / 2.0),
                    Some(OVER + (SIDE - TARGET) / 2.0),
                    None,
                    None,
                ),
        );
    }
    out
}

/// Tests only: the accessible name of the `i`th chip's thumbnail, `None` with no thumbnail.
#[cfg(test)]
pub(crate) fn named(rt: &rune::Runtime<State>, i: usize) -> Option<String> {
    let key = format!("chip-thumb-{i}");
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key.as_str()))
        .and_then(|e| e.accessible_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_jpeg_gif_webp_and_heic_are_images_and_others_are_not() {
        for name in [
            "a.png", "b.JPG", "c.jpeg", "d.gif", "e.webp", "f.HEIC", "g.heif",
        ] {
            assert!(is_image(name), "{name}");
        }
        for name in ["plan.pdf", "png", "notes.txt", "archive.png.zip"] {
            assert!(!is_image(name), "{name}");
        }
    }
}
