//! A role's mark (console-api.md, Role marks): one glyph from the console's `marks.json`, filled
//! in the role's colour, light or dark by the device's setting. A role or the owner with a
//! picture (Amendment 2026-12-05 (6)) has it drawn in a circle in place of the mark, once it has
//! loaded; the mark shows until then, and stays when it fails. A retired role's picture or mark is
//! drawn grayed wherever this draws it; the full-size viewer alone shows the stored picture. A
//! role with a close-up (t-2741) has that drawn here, and its picture is read by the viewer alone.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};

use rune::shape::Shape;
use rune::{El, FillRule, Pixels, SurfaceFit, el, text};
use rune_kit::Kit;
use serde::Deserialize;

use super::State;
use crate::client::nav::{Mark, Nav, RoleState};
use crate::pictures;

/// The file `yardd` embeds and the page draws from; the app draws from the same file.
const MARKS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../yard/console/marks.json"
));

#[derive(Deserialize)]
struct File {
    glyphs: Vec<Glyph>,
    colours: Vec<Colour>,
}

#[derive(Deserialize)]
struct Glyph {
    name: String,
    /// SVG path data in a 24 by 24 box, filled even-odd.
    path: String,
}

#[derive(Deserialize)]
struct Colour {
    name: String,
    light: String,
    dark: String,
}

fn file() -> &'static File {
    static FILE: OnceLock<File> = OnceLock::new();
    FILE.get_or_init(|| serde_json::from_str(MARKS).expect("marks.json is the console's own file"))
}

/// The glyph's path and the colour of `mark`, when the file holds both names.
fn lookup(mark: &Mark, dark: bool) -> Option<(&'static str, rune::Color)> {
    let f = file();
    let glyph = f.glyphs.iter().find(|g| g.name == mark.glyph)?;
    let colour = f.colours.iter().find(|c| c.name == mark.colour)?;
    let hex = if dark { &colour.dark } else { &colour.light };
    Some((&glyph.path, rune::color::hex(hex)?))
}

/// The gray of a retired role's mark, and the middle its picture's grays are drawn toward:
/// neutral, and apart from the background in light and dark.
const GRAY: u8 = 0x8c;

/// A loaded picture as it is, and as a retired role's is drawn.
struct Loaded {
    stored: Pixels,
    grayed: Pixels,
}

thread_local! {
    /// The pictures loaded, by content hash, ready to draw. The UI thread's only: the screens
    /// are drawn there, and a picture lands there.
    static PICTURES: RefCell<HashMap<String, Loaded>> = RefCell::new(HashMap::new());
    /// The retired roles of the nav the frame is drawn with.
    static RETIRED: RefCell<BTreeSet<String>> = RefCell::default();
}

/// Takes the retired roles of `nav` for what is drawn from now on.
pub(super) fn set_retired(nav: Option<&Nav>) {
    let ids = nav.map(|n| n.retired.keys().cloned().collect());
    RETIRED.with(|r| *r.borrow_mut() = ids.unwrap_or_default());
}

fn retired(role: &str) -> bool {
    RETIRED.with(|r| r.borrow().contains(role))
}

/// `rgba` without its colour, at a lower contrast, so that a picture with little colour of its
/// own still reads as grayed.
fn gray(mut rgba: Vec<u8>) -> Vec<u8> {
    for px in rgba.as_chunks_mut::<4>().0 {
        let [r, g, b, _] = px.map(u32::from);
        let light = (r * 54 + g * 183 + b * 19) >> 8;
        let v = ((light * 3 + u32::from(GRAY) * 2) / 5) as u8;
        px[..3].fill(v);
    }
    rgba
}

/// Holds the picture at `hash`, decoded, for drawing from the next frame.
pub(crate) fn land(hash: &str, width: u32, height: u32, rgba: Vec<u8>) {
    let loaded = Loaded {
        stored: Pixels::from_rgba(width, height, rgba.clone()),
        grayed: Pixels::from_rgba(width, height, gray(rgba)),
    };
    PICTURES.with(|p| p.borrow_mut().insert(hash.to_owned(), loaded));
}

/// Whether the picture at `hash` is ready to draw.
pub(crate) fn landed(hash: &str) -> bool {
    PICTURES.with(|p| p.borrow().contains_key(hash))
}

/// The picture at `hash` as it is stored, at the size it is drawn small, once it has loaded.
pub(super) fn picture(hash: &str) -> Option<Pixels> {
    PICTURES.with(|p| p.borrow().get(hash).map(|l| l.stored.clone()))
}

/// Loads each picture `nav` names that is not drawn or being loaded, off the UI thread: from
/// where it is kept, else from the console at `origin`. One that fails is asked for again after
/// the next read of the nav, as the page does.
pub(super) fn want(st: &mut State, origin: &str, nav: &Nav) {
    for (name, hash, small) in nav.pictures() {
        if landed(hash) || !st.asked.insert(hash.to_owned()) {
            continue;
        }
        let Some(handle) = st.handle.clone() else {
            continue;
        };
        let fetch = Arc::clone(&st.fetch);
        let dir = st.pictures.clone();
        let (origin, name, hash) = (origin.to_owned(), name.to_owned(), hash.to_owned());
        let failed = hash.clone();
        let spawned = rune::task::spawn("picture", move || {
            let drawn = pictures::load(&*fetch, &origin, dir.as_deref(), &name, &hash, small)
                .ok()
                .and_then(|bytes| pictures::drawn(&bytes));
            handle.update(move |st, _| {
                #[cfg(test)]
                {
                    st.tried += 1;
                }
                match drawn {
                    Some((w, h, rgba)) => land(&hash, w, h, rgba),
                    None => {
                        st.asked.remove(&hash);
                    }
                }
            });
        });
        if spawned.is_err() {
            st.asked.remove(&failed);
        }
    }
}

/// Drops every picture: a launch starts with none.
pub(super) fn forget() {
    PICTURES.with(|p| p.borrow_mut().clear());
}

/// The mark of `role` at `size` points, keyed `mark-<role>`, or its picture at `picture`, the
/// content hash the nav gives, keyed `picture-<role>` once loaded. A name the file does not hold,
/// or no mark, draws the role's initial, "Y" for the owner. A retired role's picture and mark are
/// grayed. `running` adds the dot of a session running.
pub(crate) fn view(
    mark: Option<&Mark>,
    picture: Option<&str>,
    role: &str,
    size: f32,
    running: bool,
    k: &Kit,
) -> El {
    let grayed = retired(role);
    let pixels = PICTURES.with(|p| {
        let held = p.borrow();
        let l = held.get(picture?)?;
        Some(if grayed { &l.grayed } else { &l.stored }.clone())
    });
    let drawn = match (pixels, mark.and_then(|m| lookup(m, k.dark))) {
        (Some(pixels), _) => el()
            .w(size)
            .h(size)
            .radius(size / 2.0)
            .pixels_fit(&pixels, SurfaceFit::Fill)
            .key(format!("picture-{role}")),
        (None, Some((path, mut colour))) => {
            if grayed {
                colour =
                    rune::color::hex(&format!("#{GRAY:02x}{GRAY:02x}{GRAY:02x}")).unwrap_or(colour);
            }
            el().w(size)
                .h(size)
                .shape(Shape::new().view_box(24.0, 24.0).fill_svg_with(
                    path,
                    FillRule::EvenOdd,
                    colour,
                ))
                .key(format!("mark-{role}"))
        }
        (None, None) => el()
            .w(size)
            .h(size)
            .radius(size / 2.0)
            .fill(k.c.bg_deep)
            .center()
            .child(
                text(
                    super::home::name(role)
                        .chars()
                        .next()
                        .map(|c| c.to_uppercase().to_string())
                        .unwrap_or_default(),
                )
                .font(k.ty.small_medium)
                .color(k.c.text_base),
            )
            .key(format!("mark-{role}")),
    };
    let mut out = drawn.a11y_hidden();
    if running {
        out = out.child(running_dot(role, size, k));
    }
    out
}

/// The dot of a session running, for the lower right of `role`'s mark or picture of `size`
/// points, keyed `running-<role>`.
pub(crate) fn running_dot(role: &str, size: f32, k: &Kit) -> El {
    let dot = size * 0.4;
    el().key(format!("running-{role}"))
        .pin(None, None, Some(-2.0), Some(-2.0))
        .w(dot)
        .h(dot)
        .radius(dot / 2.0)
        .fill(k.c.success.icon)
        .border(1.5, k.c.bg_base)
}

/// The dot of `role`'s state for the lower right of its mark or picture, keyed
/// `<state>-<role>`, ringed in the row's background so it reads on any picture: green while
/// `working`, red when `stuck`, a hollow ring when `idle`. The row's label says it in words.
pub(crate) fn state_dot(role: &str, state: RoleState, k: &Kit) -> El {
    let inner = el().w(8.0).h(8.0).radius(4.0);
    let inner = match state {
        RoleState::Working => inner.fill(k.c.success.icon),
        RoleState::Stuck => inner.fill(k.c.danger.fg),
        RoleState::Idle => inner.fill(k.c.bg_base).border(1.5, k.c.text_muted),
    };
    el().key(format!("{}-{role}", state.word()))
        .pin(None, None, Some(-3.0), Some(-3.0))
        .w(11.0)
        .h(11.0)
        .radius(5.5)
        .fill(k.c.bg_base)
        .center()
        .child(inner)
}

#[cfg(test)]
#[path = "mark/retired_tests.rs"]
mod retired_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{KEPT, PHONE, WIDE, compare, has, home_settled, read, runtime, until};
    use image::ImageFormat;
    use rune::Runtime;
    use rune::prefs::Prefs;

    fn sha(bytes: &[u8]) -> String {
        crate::pictures::sha256_hex(bytes)
    }

    /// The fixtures with a picture for design and the owner, at the content hashes of `design`
    /// and `owner`, as the console gives them.
    fn pictured(design: &[u8], owner: &[u8]) -> Arc<Fake> {
        let fake = Fake::console();
        let mut nav: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"]["design"]["picture"] = sha(design).into();
        nav["owner"]["picture"] = sha(owner).into();
        // A job of design runs, so its picture carries the dot.
        let rows = nav["direct"].as_array_mut().expect("direct rows");
        let row = rows.iter_mut().find(|r| r["role"] == "design");
        row.expect("design's row")["state"] = "working".into();
        fake.serve("/api/nav", nav.to_string());
        Arc::new(fake)
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        crate::pictures::tests::picture(w, h, false, ImageFormat::Png)
    }

    /// Home, read, once `n` pictures have been tried.
    fn home(fake: &Arc<Fake>, prefs: Prefs, size: (f32, f32), n: u32) -> Runtime<State> {
        let mut rt = runtime(fake, prefs, size);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        until(&mut rt, |st| st.tried >= n);
        rt
    }

    fn kept_at(dir: &std::path::Path) -> Prefs {
        let mut prefs = Prefs::at(dir.join("prefs.json"));
        prefs.set("origin", KEPT).unwrap();
        prefs
    }

    #[test]
    fn a_role_s_picture_is_drawn_in_place_of_its_mark() {
        let (design, owner) = (png(200, 100), png(64, 64));
        let fake = pictured(&design, &owner);
        fake.picture("design", &sha(&design), &design);
        fake.picture("owner", &sha(&owner), &owner);
        let mut rt = home(&fake, crate::ui_tests::kept(KEPT), PHONE, 2);
        assert!(has(&rt, "picture-design") && !has(&rt, "mark-design"));
        assert!(has(&rt, "working-design"), "the dot is on the picture too");
        assert!(
            has(&rt, "mark-surveyor"),
            "a role with no picture keeps its mark"
        );
        assert!(
            read(&mut rt, move |_| landed(&sha(&owner))),
            "the owner's picture is loaded too"
        );
        compare(&mut rt, "home-picture-phone");
    }

    #[test]
    fn a_picture_that_fails_to_load_leaves_the_mark() {
        let (design, owner) = (png(100, 100), b"not a picture".to_vec());
        let fake = pictured(&design, &owner);
        // The console has no picture at that hash, and the owner's is not a picture.
        fake.picture("owner", &sha(&owner), &owner);
        let mut rt = home(&fake, crate::ui_tests::kept(KEPT), WIDE, 2);
        assert!(has(&rt, "mark-design") && !has(&rt, "picture-design"));
        assert!(!read(&mut rt, move |_| landed(&sha(&owner))));
        // Asked for again after the next read of the nav.
        fake.picture("design", &sha(&design), &design);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, |st| st.tried >= 4);
        assert!(has(&rt, "picture-design"));
    }

    #[test]
    fn a_picture_is_kept_between_launches_by_its_hash() {
        let dir = std::env::temp_dir().join(format!("yard-app-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (design, owner) = (png(100, 100), png(120, 120));
        let fake = pictured(&design, &owner);
        fake.picture("design", &sha(&design), &design);
        fake.picture("owner", &sha(&owner), &owner);
        let rt = home(&fake, kept_at(&dir), PHONE, 2);
        assert!(has(&rt, "picture-design"));
        assert!(dir.join("pictures").join(sha(&design)).exists());
        drop(rt);
        // The next launch: a console that serves no pictures.
        let next = pictured(&design, &owner);
        let rt = home(&next, kept_at(&dir), PHONE, 2);
        assert!(has(&rt, "picture-design"));
        assert!(
            next.asked().iter().all(|u| !u.contains("/api/pictures/")),
            "{:?}",
            next.asked()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_mark_in_the_fixtures_is_in_the_file() {
        let nav: crate::client::nav::Nav = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        for d in &nav.direct {
            let m = d.mark.as_ref().unwrap();
            assert!(lookup(m, false).is_some(), "{m:?}");
            assert!(lookup(m, true).is_some(), "{m:?}");
        }
    }

    #[test]
    fn an_unknown_name_has_no_drawing() {
        let m = Mark {
            glyph: "nothing".into(),
            colour: "green".into(),
        };
        assert!(lookup(&m, false).is_none());
    }
}
