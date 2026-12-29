//! "Your picture" (console-api.md Amendment (6), reached from Settings by D-305-1): the owner's
//! picture or mark, a choice of a picture to set, and Remove. A picture chosen is fitted to
//! `yardd`'s limits and sent at once; one at a time.

use std::sync::Arc;

use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Device, Screen, State, home, mark, settings};
use crate::client::Fetch;
use crate::client::picture::{self, WriteError, Written};
use crate::pictures;
use crate::platform::{self, Picked};

pub(crate) const ABOUT: &str = "A PNG, JPEG or WebP, at most 512 KB and 64 to 1024 pixels a side. Large photos are made smaller to fit. It is shown in a circle wherever your mark is.";

pub(crate) struct Picture {
    /// The content hash of the owner's picture, as last known; `None` without one.
    pub(crate) hash: Option<String>,
    /// A picture is being fitted or a write is out: nothing else is sent until it lands.
    pub(crate) busy: bool,
    /// What the last choice came to: the console's words, or why nothing was sent.
    pub(crate) line: Option<String>,
}

impl Picture {
    pub(crate) fn new(hash: Option<String>) -> Picture {
        Picture {
            hash,
            busy: false,
            line: None,
        }
    }
}

/// The screen in the stack, wherever it is.
fn find(st: &mut State) -> Option<&mut Picture> {
    st.screens.iter_mut().find_map(|(_, s)| match s {
        Screen::Picture(p) => Some(p),
        _ => None,
    })
}

/// What a write came to: the console's answer, and the picture sent with it decoded for drawing.
type Sent = (
    Result<Written, WriteError>,
    Option<(Vec<u8>, (u32, u32, Vec<u8>))>,
);

/// A write, which may be made twice: once more after sign-in.
type Job = Arc<dyn Fn(&dyn Fetch, &str) -> Result<Sent, String> + Send + Sync>;

/// Runs `job` off the UI thread with the kept origin, and lands what it gives. `again` when it
/// is the one made by itself after sign-in, which is not made a third time.
fn work(st: &mut State, job: Job, again: bool) {
    let Some(origin) = st.kept() else {
        return;
    };
    let Some(p) = find(st) else {
        return;
    };
    p.busy = true;
    p.line = Some("Sending".into());
    let retry = (!again).then(|| Arc::clone(&job));
    let started = super::run(
        st,
        move |fetch| job(fetch, &origin),
        move |st, answer, _| {
            landed(st, answer, retry);
        },
    );
    if !started {
        landed(st, Ok((Err(WriteError::NoAnswer), None)), None);
    }
}

/// Lands a write's answer; a 401 `sign_in` opens the sign-in sheet when `retry` is the write to
/// make once more.
fn landed(st: &mut State, answer: Result<Sent, String>, retry: Option<Job>) {
    if let (Ok((Err(WriteError::SignIn), _)), Some(job)) = (&answer, retry) {
        super::signin::refused(
            st,
            Box::new(move |st, signed| {
                if signed {
                    work(st, job, true);
                } else if let Some(p) = find(st) {
                    p.busy = false;
                    p.line = Some(WriteError::SignIn.line());
                }
            }),
        );
        return;
    }
    let (line, written) = match answer {
        Err(why) => (why, None),
        Ok((Err(e), _)) => (e.line(), None),
        Ok((Ok(written), sent)) => {
            // The picture sent is the one stored: it is kept and drawn under the hash the
            // console gives it, with no fetch.
            if let (Some(hash), Some((bytes, (w, h, rgba)))) = (&written.picture, sent) {
                mark::land(hash, w, h, rgba);
                if let Some(dir) = &st.pictures {
                    pictures::keep(dir, hash, &bytes);
                }
            }
            let line = match written.text {
                t if !t.is_empty() => t,
                _ if written.picture.is_some() => "Your picture is set".into(),
                _ => "Your picture is cleared".into(),
            };
            (line, Some(written.picture))
        }
    };
    // The write is done whether or not the screen is still open: Home takes the new hash at
    // once, so a sheet opened again shows it, and reads the nav again.
    if let Some(hash) = &written {
        home::set_owner_picture(st, hash.clone());
        home::refresh(st);
    }
    if let Some(p) = find(st) {
        p.busy = false;
        p.line = Some(line);
        if let Some(hash) = written {
            p.hash = hash;
        }
    }
}

/// "Choose a picture": the photo library on iPhone, the open panel on the Mac.
fn choose(st: &mut State, tx: &mut Tx) {
    if find(st).is_none_or(|p| p.busy) {
        return;
    }
    platform::pick_picture(tx, picked);
}

fn picked(st: &mut State, picked: Picked) {
    let bytes = match picked {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return,
        Err(why) => {
            if let Some(p) = find(st) {
                p.line = Some(why);
            }
            return;
        }
    };
    if find(st).is_none_or(|p| p.busy) {
        return;
    }
    let job: Job = Arc::new(move |fetch, origin| {
        let fitted = pictures::fit(bytes.clone())?;
        let drawn = pictures::drawn(&fitted);
        let written = picture::set(fetch, origin, &fitted);
        Ok((written, drawn.map(|d| (fitted, d))))
    });
    work(st, job, false);
}

fn remove(st: &mut State) {
    if find(st).is_none_or(|p| p.busy) {
        return;
    }
    work(
        st,
        Arc::new(|fetch, origin| Ok((picture::clear(fetch, origin), None))),
        false,
    );
}

pub(crate) fn view(p: &Picture, k: &Kit, back: bool, device: &Device) -> El {
    let now = if p.hash.is_some() {
        "Your picture now."
    } else {
        "No picture: your mark is shown."
    };
    let mut buttons = row().w_full().flex_wrap().gap(8.0).child(
        Button::new(if p.busy {
            "Sending"
        } else {
            "Choose a picture"
        })
        .variant(ButtonVariant::Contrast)
        .disabled(p.busy)
        .on_press(choose)
        .build(k)
        .key("picture-choose"),
    );
    if p.hash.is_some() {
        buttons = buttons.child(
            super::wrapping("Remove your picture".into(), k, |b| {
                b.variant(ButtonVariant::Danger)
                    .disabled(p.busy)
                    .on_press(remove)
            })
            .key("picture-remove"),
        );
    }
    let mut body = col()
        .w_full()
        .px(16.0)
        .pt(8.0)
        .gap(16.0)
        .child(text(ABOUT).font(k.ty.ui).color(k.c.text_muted).wrap())
        .child(
            row()
                .gap(12.0)
                .center_y()
                .child(mark::view(None, p.hash.as_deref(), "owner", 48.0, false, k))
                .child(
                    text(now)
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .key("picture-now"),
                ),
        )
        .child(buttons);
    if let Some(line) = &p.line {
        body = body.child(
            text(line.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .key("picture-line"),
        );
    }
    col()
        .key("picture")
        .w_full()
        .h_full()
        .child(settings::head("Your picture", back, k))
        .child(
            col()
                .key("picture-body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(super::settings::column(body, k, device)),
        )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use image::ImageFormat;
    use rune::Runtime;

    use super::*;
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, PHONE, WIDE, click, compare, has, home_settled, kept, read, runtime, texts, until,
    };

    const SET: &str = r#"{"ok":true,"text":"Your picture is set","picture":"5e7"}"#;

    fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    /// Home, then Settings, then Your picture.
    fn sheet(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = home(fake, PHONE);
        click(&mut rt, "home-settings");
        click(&mut rt, "settings-picture");
        assert!(has(&rt, "picture"));
        rt
    }

    fn file(tag: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("yard-app-{tag}-{}.png", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn line(rt: &mut Runtime<State>) -> Option<String> {
        read(rt, |st| match st.top() {
            Screen::Picture(p) => p.line.clone(),
            _ => None,
        })
    }

    fn idle(st: &State) -> bool {
        matches!(st.top(), Screen::Picture(p) if !p.busy)
    }

    /// Presses "Choose a picture" and picks `bytes` in the dialog.
    fn pick(rt: &mut Runtime<State>, tag: &str, bytes: &[u8]) {
        click(rt, "picture-choose");
        assert!(rt.file_dialog().is_some(), "the picker is open");
        let path = file(tag, bytes);
        rt.resolve_file_dialog(Some(path.clone())).unwrap();
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        until(rt, idle);
        let _ = std::fs::remove_file(path);
    }

    fn picture(w: u32, h: u32, noise: bool) -> Vec<u8> {
        crate::pictures::tests::picture(w, h, noise, ImageFormat::Png)
    }

    #[test]
    fn settings_holds_your_picture_under_what_you_see() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        click(&mut rt, "home-settings");
        assert!(texts(&rt).contains(&"What you see".to_owned()));
        compare(&mut rt, "settings-phone");
        click(&mut rt, "settings-picture");
        assert!(!has(&rt, "picture-remove"), "no picture to remove");
        compare(&mut rt, "picture-phone");
        click(&mut rt, "back");
        assert!(has(&rt, "settings"));
    }

    #[test]
    fn on_the_mac_settings_opens_from_the_left_column() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, WIDE);
        click(&mut rt, "side-settings");
        assert!(has(&rt, "settings") && has(&rt, "home"));
        click(&mut rt, "settings-picture");
        assert!(has(&rt, "picture"));
        compare(&mut rt, "picture-1200");
        click(&mut rt, "back");
        assert!(has(&rt, "settings"));
    }

    #[test]
    fn a_picture_picked_is_sent_as_it_is_and_drawn() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, SET);
        let mut rt = sheet(&fake);
        let bytes = picture(200, 200, false);
        pick(&mut rt, "set", &bytes);
        assert_eq!(
            fake.written(),
            [(Method::Post, format!("{KEPT}/api/picture"), bytes)]
        );
        assert_eq!(line(&mut rt).as_deref(), Some("Your picture is set"));
        assert!(
            has(&rt, "picture-owner"),
            "drawn from the bytes sent, with no fetch"
        );
        assert!(has(&rt, "picture-remove"));
        assert!(fake.asked().iter().all(|u| !u.contains("/api/pictures/")));
        compare(&mut rt, "picture-set-phone");
    }

    #[test]
    fn a_large_picture_is_fitted_before_it_is_sent() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, SET);
        let mut rt = sheet(&fake);
        pick(&mut rt, "large", &picture(1100, 1100, true));
        let written = fake.written();
        let (_, _, body) = &written[0];
        assert!(body.starts_with(&[0xff, 0xd8, 0xff]), "a JPEG");
        assert!(body.len() <= crate::pictures::MAX_BYTES);
        let img = image::load_from_memory(body).unwrap();
        assert_eq!((img.width(), img.height()), (1024, 1024));
    }

    #[test]
    fn a_picture_under_64_pixels_is_refused_and_nothing_is_sent() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake);
        pick(&mut rt, "small", &picture(50, 50, false));
        assert!(fake.written().is_empty());
        assert_eq!(
            line(&mut rt).as_deref(),
            Some("Not sent: A picture must be 64 to 1024 pixels a side; this one is 50×50.")
        );
    }

    #[test]
    fn cancelling_the_picker_sends_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake);
        click(&mut rt, "picture-choose");
        rt.resolve_file_dialog(None).unwrap();
        rt.frame(1.0 / 60.0);
        assert!(fake.written().is_empty());
        assert_eq!(line(&mut rt), None);
    }

    #[test]
    fn the_owner_removes_their_picture() {
        let fake = Arc::new(Fake::console());
        let mut nav: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["owner"]["picture"] = "0e0e".into();
        fake.serve("/api/nav", nav.to_string());
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"Your picture is cleared","picture":null}"#,
        );
        let mut rt = sheet(&fake);
        assert!(texts(&rt).contains(&"Your picture now.".to_owned()));
        click(&mut rt, "picture-remove");
        until(&mut rt, idle);
        assert_eq!(
            fake.written(),
            [(Method::Delete, format!("{KEPT}/api/picture"), Vec::new())]
        );
        assert_eq!(line(&mut rt).as_deref(), Some("Your picture is cleared"));
        assert!(!has(&rt, "picture-remove") && has(&rt, "mark-owner"));
    }

    #[test]
    fn a_write_that_lands_after_the_sheet_is_left_still_updates_home() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake);
        click(&mut rt, "back");
        click(&mut rt, "back");
        assert!(has(&rt, "home") && !has(&rt, "picture"));
        let before = fake
            .asked()
            .iter()
            .filter(|u| u.ends_with("/api/nav"))
            .count();
        let mut owner = None;
        rt.update(|st, _| {
            let done = Written {
                text: String::new(),
                picture: Some("5e7".into()),
            };
            landed(st, Ok((Ok(done), None)), None);
            owner = home::nav(st).and_then(|n| n.picture("owner").map(str::to_owned));
        });
        assert_eq!(owner.as_deref(), Some("5e7"));
        until(&mut rt, home_settled);
        let after = fake
            .asked()
            .iter()
            .filter(|u| u.ends_with("/api/nav"))
            .count();
        assert!(after > before, "Home reads the nav again");
    }

    #[test]
    fn a_refused_write_says_why() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
        let mut rt = sheet(&fake);
        choose_file(&mut rt, "signin", &picture(100, 100, false));
        // The sign-in sheet opens; Cancel gives the line (app.md, Sign-in).
        until(&mut rt, |st| st.signin.open);
        crate::ui_tests::tap(&mut rt, "signin-cancel");
        until(&mut rt, idle);
        assert_eq!(
            line(&mut rt).as_deref(),
            Some("Not sent: sign in to Yard first")
        );
        assert!(!has(&rt, "picture-remove"));
    }

    #[test]
    fn a_write_refused_for_sign_in_is_made_once_more_after_it() {
        let fake = Arc::new(Fake::console());
        fake.answer_auth(
            "/auth/login/options",
            200,
            r#"{"publicKey":{"challenge":"c","rpId":"yard.example.ts.net"}}"#,
        );
        fake.answer_auth("/auth/login", 200, r#"{"ok":true,"token":"tok-1"}"#);
        fake.require_session("tok-1");
        fake.answer_writes(200, SET);
        let mut rt = sheet(&fake);
        rt.update(|st, _| st.passkey = Arc::new(crate::fixtures::Passkeys::signing()));
        choose_file(&mut rt, "again", &picture(100, 100, false));
        until(&mut rt, |st| st.signin.open);
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |st| !st.signin.open);
        until(&mut rt, idle);
        let sets = fake
            .written()
            .iter()
            .filter(|(m, url, _)| *m == Method::Post && url.ends_with("/api/picture"))
            .count();
        assert_eq!(
            sets, 2,
            "the refused write, then the one made after sign-in"
        );
        assert_eq!(line(&mut rt).as_deref(), Some("Your picture is set"));
        assert!(has(&rt, "picture-remove"));
    }

    /// Picks the file in the open panel and leaves the write to land.
    fn choose_file(rt: &mut Runtime<State>, tag: &str, bytes: &[u8]) {
        click(rt, "picture-choose");
        let path = file(tag, bytes);
        rt.resolve_file_dialog(Some(path.clone())).unwrap();
        rt.frame(1.0 / 60.0);
        // The panel's answer carries the bytes: the file is not needed after.
        let _ = std::fs::remove_file(path);
    }
}
