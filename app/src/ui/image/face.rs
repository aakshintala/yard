//! A role's picture at full size (app.md, Files on a post in the app; t-1579). A press on the
//! picture in a message, in the role list under Direct or at the head of the role's sheet opens
//! the stored picture, up to 1024 pixels a side, on the post images' own screen (`image.rs`),
//! titled with the role's display name. It is read as the mark's small picture is (kept on disk,
//! else from the console) and the small one, the close-up when the role has one (t-2741), shows
//! enlarged until it arrives. A role with no picture drawn has no control here, and neither has
//! the owner.

use std::cell::RefCell;
use std::sync::Arc;

use rune::{El, Image as Picture, ImageError, ImageId, Pixels, el};

use super::{Bytes, CACHE, FULL_SIDE, Image};
use crate::pictures;
use crate::ui::{Screen, State, home, mark};

/// The picture a viewer shows: whose it is, its content hash, and the hash of what is drawn small
/// for it, which differs when the role has a close-up.
#[derive(Clone)]
pub(crate) struct Face {
    pub(crate) role: String,
    pub(crate) hash: String,
    pub(crate) drawn: String,
}

/// The console and hash of a picture, its image and its original bytes.
type Shown = ((String, String), Picture, Bytes);

thread_local! {
    /// The one picture the full-size screen shows.
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

/// Lets go of the picture held, as its screen closes.
pub(super) fn drop_shown() {
    SHOWN.with(|s| *s.borrow_mut() = None);
}

/// The cache's key: apart from every file's, whose key starts with the console's origin.
fn image_id(origin: &str, hash: &str) -> ImageId {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    for part in ["picture", origin, hash] {
        ctx.update(part.as_bytes());
        ctx.update(&[0]);
    }
    let mut id = [0; 32];
    id.copy_from_slice(ctx.finish().as_ref());
    id
}

/// Reads and decodes `face` at full size. One read or being read is kept; one that failed is read
/// again, which is what Retry does.
pub(super) fn want(st: &mut State, origin: &str, face: &Face) {
    let at = (origin.to_owned(), face.hash.clone());
    let failed = match SHOWN.with(|s| s.borrow_mut().take()) {
        Some((k, i, b)) if k == at && i.error().is_none() => {
            SHOWN.with(|s| *s.borrow_mut() = Some((k, i, b)));
            return;
        }
        Some((k, i, _)) if k == at => Some(i),
        _ => None,
    };
    let bytes = Bytes::default();
    let slot = Arc::clone(&bytes);
    let fetch = Arc::clone(&st.fetch);
    let dir = st.pictures.clone();
    let (origin, role, hash) = (origin.to_owned(), face.role.clone(), face.hash.clone());
    let key = image_id(&origin, &hash);
    let image = CACHE.with(|c| {
        let c = c.borrow();
        let cache = c.as_ref()?;
        if let Some(old) = &failed {
            cache.evict(old.id());
        }
        Some(
            cache.fetch_keyed_scaled(key, FULL_SIDE as f32, 1.0, move |_| {
                pictures::load(&*fetch, &origin, dir.as_deref(), &role, &hash, false)
                    .map(|b| {
                        let b: Arc<[u8]> = Arc::from(b);
                        if let Ok(mut slot) = slot.lock() {
                            *slot = Some(Arc::clone(&b));
                        }
                        b
                    })
                    .map_err(|e| ImageError(format!("{e:?}")))
            }),
        )
    });
    SHOWN.with(|s| *s.borrow_mut() = image.map(|i| (at, i, bytes)));
}

/// The full picture's pixels once decoded, and whether reading it failed.
pub(super) fn full(origin: &str, face: &Face) -> (Option<Pixels>, bool) {
    SHOWN.with(|s| match &*s.borrow() {
        Some(((o, h), image, _)) if o == origin && *h == face.hash => (
            image.size().map(|_| image.pixels().clone()),
            image.error().is_some(),
        ),
        _ => (None, false),
    })
}

/// The picture's original bytes, once it is decoded.
pub(super) fn bytes(origin: &str, face: &Face) -> Option<Arc<[u8]>> {
    SHOWN.with(|s| match &*s.borrow() {
        Some(((o, h), image, bytes))
            if o == origin && *h == face.hash && image.size().is_some() =>
        {
            bytes.lock().ok()?.clone()
        }
        _ => None,
    })
}

/// Opens the picture of `role` at full size, from the control drawn with the picture at `drawn`.
pub(crate) fn open(st: &mut State, role: &str, drawn: &str) {
    let Some(origin) = st.kept() else {
        return;
    };
    let full = home::nav(st).and_then(|n| n.picture(role));
    let face = Face {
        role: role.to_owned(),
        hash: full.unwrap_or(drawn).to_owned(),
        drawn: drawn.to_owned(),
    };
    want(st, &origin, &face);
    crate::ui::places::cover(st);
    crate::ui::push(
        st,
        Screen::Image(Image::of_face(origin, home::name(role), face)),
    );
}

/// The drawn hash of `role`'s picture when there is one to open: it has one and it is drawn.
pub(crate) fn opens<'a>(role: &str, hash: Option<&'a str>) -> Option<&'a str> {
    hash.filter(|h| role != "owner" && mark::landed(h))
}

/// `drawn`, `role`'s mark or picture at `size` points and hash `hash`, as the control that opens
/// its picture at full size.
fn control(drawn: El, role: &str, hash: &str, size: f32) -> El {
    let key = format!("face-{role}");
    let (role, hash) = (role.to_owned(), hash.to_owned());
    el().key(key)
        .w(size)
        .h(size)
        .radius(size / 2.0)
        .on_press(move |st: &mut State| open(st, &role, &hash))
        .child(drawn)
}

/// The picture in a message or at the head of a sheet: a button of its own.
pub(crate) fn button(drawn: El, role: &str, hash: Option<&str>, size: f32) -> El {
    match opens(role, hash) {
        Some(hash) => control(drawn, role, hash, size)
            .role("button")
            .focusable(true)
            .label(format!("{}, picture", home::name(role))),
        None => drawn,
    }
}

/// The picture inside a list row, which stays one stop for VoiceOver: the row offers the picture
/// as an action of its own ([`action`]).
pub(crate) fn in_row(drawn: El, role: &str, hash: Option<&str>, size: f32) -> El {
    match opens(role, hash) {
        Some(hash) => control(drawn, role, hash, size).a11y_hidden(),
        None => drawn,
    }
}

/// Adds "View picture" to the row of `role`, when it has one to open.
pub(crate) fn action(row: El, role: &str, hash: Option<&str>) -> El {
    let Some(hash) = opens(role, hash) else {
        return row;
    };
    let (role, hash) = (role.to_owned(), hash.to_owned());
    row.a11y_action("view-picture", "View picture", move |st: &mut State, _| {
        open(st, &role, &hash)
    })
}

/// The name Share gives the picture's file: its title, with the ending its bytes call for.
pub(super) fn file_name(title: &str, bytes: &[u8]) -> String {
    let ending = if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "jpg"
    } else if bytes.starts_with(b"RIFF") {
        "webp"
    } else {
        "png"
    };
    format!("{title}.{ending}")
}

#[cfg(test)]
mod tests;
