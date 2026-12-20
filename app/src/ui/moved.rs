//! The moved-console notice (app.md, Sign-in, "When the console moved"). At launch, a kept
//! origin whose host is not the console's host the app was built for, the one its associated
//! domain names, is a console its passkeys cannot sign in to. One notice says so and offers the
//! built-in host's address: "Use new address" replaces the kept origin, opens Home there and the
//! sign-in sheet; "Keep old address" keeps it. Declining is not remembered (D-1222-1), so the
//! notice shows at every launch while the two hosts differ.

use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit};

use super::{ORIGIN, Screen, State, home};

/// The host of an origin such as `https://host:8443`, lowercased.
fn host(origin: &str) -> String {
    let rest = origin.split_once("://").map_or(origin, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = authority.rsplit_once(':').map_or(authority, |(h, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            authority
        }
    });
    host.to_ascii_lowercase()
}

/// The host to offer, when `kept` names another host than `built`, the bundle's console host.
/// No kept origin (the field opens) or no built-in host (a build not installed) offers nothing.
pub fn check(kept: Option<&str>, built: Option<&str>) -> Option<String> {
    let (kept, built) = (kept?, built?);
    (host(kept) != built.to_ascii_lowercase()).then(|| built.to_owned())
}

/// The line the notice says.
pub fn line(host: &str) -> String {
    format!("The console moved to {host}. Use the new address?")
}

/// "Use new address": the kept origin becomes the built-in host's, Home opens there and the
/// sign-in sheet opens over it. A failed save keeps the new origin for this run (D-605-1).
fn accept(st: &mut State, _: &mut Tx) {
    let Some(host) = st.moved.take() else {
        return;
    };
    let origin = format!("https://{host}");
    if let Err(e) = crate::prefs::set(&mut st.prefs, ORIGIN, &origin) {
        eprintln!("yard: {e}");
        st.unsaved = true;
    }
    st.attempt += 1;
    super::reset(st, Screen::Home(home::Home::loading(origin)));
    super::signin::restore(st);
    home::refresh(st);
    super::signin::open(st);
}

/// "Keep old address": the notice closes and the kept origin stays. Nothing is kept of it.
fn decline(st: &mut State) {
    st.moved = None;
}

/// The notice, over whatever is drawn.
pub fn sheet(st: &State, k: &Kit, width: f32, layer: &mut Vec<El>) {
    let Some(host) = &st.moved else {
        return;
    };
    let body = col()
        .gap(12.0)
        .px(16.0)
        .pb(16.0)
        .child(
            text(line(host))
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .key("moved-line"),
        )
        .child(
            row()
                .gap(8.0)
                .flex_wrap()
                .child(
                    Button::new("Use new address")
                        .variant(ButtonVariant::Contrast)
                        .on_press(accept)
                        .build(k)
                        .key("moved-accept"),
                )
                .child(
                    Button::new("Keep old address")
                        .on_press(decline)
                        .build(k)
                        .key("moved-decline"),
                ),
        );
    Dialog::new("moved", "Console moved")
        .open(true)
        .width(width.min(400.0) - 32.0)
        .fit()
        .close_button(false)
        .click_outside(false)
        .child(body)
        .on_close(decline)
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use rune::prefs::Prefs;

    use super::*;
    use crate::fixtures::Fake;
    use crate::profile::Profile;
    use crate::ui;
    use crate::ui_tests::{KEPT, PHONE, click, compare, device, has, headless, read, texts};

    const MOVED: &str = "yard.tail0.ts.net";

    /// The app at launch, built for `built`, with `prefs`.
    fn launch(prefs: Prefs, built: Option<&str>) -> Runtime<State> {
        let fake = Arc::new(Fake::console());
        let mut d = device(PHONE, Profile::None);
        d.info.console_host = built.map(str::to_owned);
        let mut rt = headless(ui::app(fake as _, prefs, d), PHONE);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn file_prefs(tag: &str) -> (std::path::PathBuf, Prefs) {
        let dir = std::env::temp_dir().join(format!("yard-app-moved-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut prefs = Prefs::at(dir.join("prefs.json"));
        prefs.set("origin", KEPT).unwrap();
        (dir, prefs)
    }

    #[test]
    fn only_another_host_is_offered() {
        assert_eq!(check(Some(KEPT), Some(MOVED)), Some(MOVED.to_owned()));
        assert_eq!(check(Some(KEPT), Some("yard.example.ts.net")), None);
        // The host alone counts: case and a forwarded port are the same console.
        assert_eq!(
            check(
                Some("https://Yard.Example.ts.net:8443"),
                Some("yard.example.ts.net")
            ),
            None
        );
        assert_eq!(check(None, Some(MOVED)), None, "the field opens instead");
        assert_eq!(check(Some(KEPT), None), None, "a build not installed");
    }

    /// The notice shows at launch, and accepting it keeps the built-in host's address, opens Home
    /// there and the sign-in sheet over it.
    #[test]
    fn accepting_the_notice_replaces_the_kept_origin_and_opens_sign_in() {
        let (dir, prefs) = file_prefs("accept");
        let mut rt = launch(prefs, Some(MOVED));
        assert!(has(&rt, "moved-line"));
        let shown = texts(&rt);
        for words in [
            "Console moved",
            "The console moved to yard.tail0.ts.net. Use the new address?",
            "Use new address",
            "Keep old address",
        ] {
            assert!(shown.contains(&words.to_owned()), "{words} in {shown:?}");
        }
        compare(&mut rt, "moved-phone");
        click(&mut rt, "moved-accept");
        let new = format!("https://{MOVED}");
        assert_eq!(read(&mut rt, |st| st.kept()), Some(new.clone()));
        assert!(read(&mut rt, |st| st.moved.is_none()));
        assert!(!has(&rt, "moved-line"));
        let origin = read(&mut rt, |st| match st.top() {
            Screen::Home(h) => Some(h.origin.clone()),
            _ => None,
        });
        assert_eq!(origin, Some(new.clone()));
        assert!(read(&mut rt, |st| st.signin.open), "sign-in follows");
        drop(rt);
        // Saved: the next launch opens on the new address with no notice.
        let rt = launch(Prefs::at(dir.join("prefs.json")), Some(MOVED));
        assert!(!has(&rt, "moved-line"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// Declining keeps the kept origin, and is not remembered: the next launch shows it again.
    #[test]
    fn declining_keeps_the_origin_and_the_notice_shows_again_at_the_next_launch() {
        let (dir, prefs) = file_prefs("decline");
        let mut rt = launch(prefs, Some(MOVED));
        click(&mut rt, "moved-decline");
        assert!(!has(&rt, "moved-line"));
        assert_eq!(read(&mut rt, |st| st.kept()), Some(KEPT.to_owned()));
        assert!(!read(&mut rt, |st| st.signin.open));
        drop(rt);
        let rt = launch(Prefs::at(dir.join("prefs.json")), Some(MOVED));
        assert!(has(&rt, "moved-line"), "a decline is not kept");
        std::fs::remove_dir_all(dir).ok();
    }

    /// The kept origin on the built-in host, and a build that names no host, show no notice.
    #[test]
    fn the_same_host_or_no_built_in_host_shows_nothing() {
        for built in [Some("yard.example.ts.net"), None] {
            let mut prefs = Prefs::memory();
            prefs.set("origin", KEPT).unwrap();
            let rt = launch(prefs, built);
            assert!(!has(&rt, "moved-line"), "{built:?}");
        }
    }
}
