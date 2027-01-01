//! The band at the top of the Mac's window that holds its close, minimise and zoom buttons:
//! nothing is drawn under them (t-430), and the full-size image keeps them over it (D-430-1).

use std::sync::Arc;

use rune::{Chrome, ElementInfo, Runtime};

use crate::ui::State;

use super::thread::tests::{image_open, opened, with_files};
use crate::fixtures::Fake;
use crate::ui::{Screen, settings::open_from_menu};
use crate::ui_tests::{PHONE, WIDE, has, home_ready, rect, until};

/// Runs `f` on a thread with room for the many large frames a debug build gives the
/// every-screen loops, and passes on its panic.
fn big_stack(f: fn()) {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(f)
        .expect("a thread")
        .join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e));
}

/// Whether two rectangles, `[x, y, w, h]`, share any point.
fn overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

#[test]
fn the_mac_keeps_an_empty_band_over_every_screen_and_the_phone_does_not() {
    for size in [(600.0, 800.0), WIDE] {
        let rt = home_ready(size);
        assert_eq!(
            rect(&rt, "window-band"),
            [0.0, 0.0, size.0, 28.0],
            "at {size:?}"
        );
        let [_, y, _, _] = rect(&rt, "home-title");
        assert!(y >= 28.0, "home-title top {y} is in the band at {size:?}");
        let lights = Chrome::DEFAULT
            .traffic_light_rects()
            .expect("the Mac's buttons");
        for e in crate::ui_tests::on_screen(&rt) {
            let key = e.key.as_deref().unwrap_or("");
            if key == "window-band" || !(e.text.is_some() || e.focusable) {
                continue;
            }
            for l in lights {
                assert!(
                    !overlap(e.rect, l),
                    "{key:?} {:?} is under the buttons at {size:?}",
                    e.rect
                );
            }
        }
    }
    let rt = home_ready(PHONE);
    assert!(!has(&rt, "window-band"));
}

/// Opens every screen of the app, one at a time, over a Home read from the fixtures: its
/// name, and the runtime showing it.
fn every_screen(size: (f32, f32)) -> Vec<(&'static str, Runtime<State>)> {
    let click = |rt: &mut Runtime<State>, key: &str| {
        crate::ui_tests::tap(rt, key);
        rt.frame(1.0 / 60.0);
    };
    // A few frames for what animates in. A screen that reads off the UI thread is first waited
    // on with `until`: frames alone take no real time, so its read may not have landed (t-1029).
    let settled = |rt: &mut Runtime<State>| {
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    };
    // Settings, then the row `row` (scrolled into view) and the rows `then` after it.
    let settings = |rows: &[&str]| {
        let mut rt = home_ready(size);
        rt.update(open_from_menu);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
        );
        for row in rows {
            for _ in 0..8 {
                let at = |rt: &Runtime<State>, k: &str| {
                    crate::ui_tests::on_screen(rt)
                        .into_iter()
                        .find(|e| e.key.as_deref() == Some(k))
                        .map(|e| e.rect)
                };
                let (Some(list), Some(r)) = (at(&rt, "settings-list"), at(&rt, row)) else {
                    break;
                };
                if r[1] >= list[1] && r[1] + r[3] <= list[1] + list[3] {
                    break;
                }
                let dy = if r[1] < list[1] { 300.0 } else { -300.0 };
                rt.wheel(list[0] + list[2] / 2.0, list[1] + list[3] / 2.0, dy);
                rt.frame(1.0 / 60.0);
            }
            crate::ui_tests::tap(&mut rt, row);
            rt.frame(1.0 / 60.0);
        }
        settled(&mut rt);
        rt
    };
    let mut out = Vec::new();
    out.push(("home", home_ready(size)));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::act::open(st, crate::ui::act::Stopping::Workers));
    settled(&mut rt);
    out.push(("act", rt));
    let fake = Arc::new(Fake::console());
    let mut rt =
        crate::ui_tests::runtime(&fake, crate::ui_tests::kept(crate::ui_tests::KEPT), size);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, crate::ui_tests::home_settled);
    click(&mut rt, "channel-identities");
    until(&mut rt, |st| {
        st.screens.iter().any(
            |(_, s)| matches!(s, Screen::Channel(c) if !matches!(c.read, crate::ui::channel::Read::Loading)),
        )
    });
    out.push(("channel", rt));
    let mut rt = crate::ui_tests::runtime(
        &Arc::new(Fake::console()),
        rune::prefs::Prefs::memory(),
        size,
    );
    settled(&mut rt);
    out.push(("field", rt));
    let mut rt = crate::ui_tests::home_owing(7, size);
    crate::ui_tests::inbox(&mut rt);
    settled(&mut rt);
    out.push(("recent", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::recent::open(st));
    until(&mut rt, crate::ui::recent::loaded);
    settled(&mut rt);
    out.push(("recent", rt));
    out.push(("passkey", settings(&["settings-passkey-2"])));
    out.push(("picture", settings(&["settings-picture"])));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::search::open(st));
    until(&mut rt, crate::ui::search::settled);
    settled(&mut rt);
    out.push(("search", rt));
    out.push(("section", settings(&["settings-models"])));
    out.push((
        "setting",
        settings(&["settings-models", "setting-models.fix"]),
    ));
    out.push(("settings", settings(&[])));
    let mut rt = settings(&["settings-skills"]);
    until(&mut rt, crate::ui::skills_settings::settled);
    out.push(("skills-settings", rt));
    let mut rt = settings(&["settings-skills"]);
    until(&mut rt, crate::ui::skills_settings::settled);
    click(&mut rt, "skills-target-roles.chief.skills");
    out.push(("skill-selections", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::skill_text::open(st, "diagnose".into()));
    until(&mut rt, crate::ui::skill_text::settled);
    out.push(("skill-text", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::push(st, Screen::Stub(crate::ui::stub::Stub::new("Settings"))));
    settled(&mut rt);
    out.push(("stub", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::session::open(st, 12, None));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Session(s) if !matches!(s.read, crate::ui::session::Read::Loading)),
    );
    settled(&mut rt);
    out.push(("session", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| {
        let off = "Push to the app is off: set apns_topic in [console]".to_owned();
        crate::ui::push(
            st,
            Screen::Notifications(crate::ui::notifications::Notifications::new(
                Some(crate::client::push::Push {
                    app_off: Some(off),
                    app_key_refused: false,
                    settings: Default::default(),
                    devices: Vec::new(),
                }),
                Default::default(),
                "iPhone".into(),
            )),
        )
    });
    settled(&mut rt);
    out.push(("notifications", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::system::open(st));
    until(&mut rt, crate::ui::system::settled);
    settled(&mut rt);
    out.push(("system", rt));
    out.push(("thread", opened(&Arc::new(Fake::console()), size, 500)));
    let fake = Arc::new(Fake::console());
    with_files(&fake);
    let mut rt = opened(&fake, size, 500);
    image_open(&mut rt);
    out.push(("image", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::hidden::open(st));
    until(&mut rt, crate::ui::hidden::settled);
    settled(&mut rt);
    out.push(("hidden", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::reports::open(st));
    until(&mut rt, crate::ui::reports::settled);
    settled(&mut rt);
    out.push(("reports", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::reports::open(st));
    rt.update(|st, _| crate::ui::report::open_standing(st, "example/yard", "Where yard stands"));
    until(&mut rt, |st| {
        crate::ui::reports::settled(st) && crate::ui::report::settled(st)
    });
    settled(&mut rt);
    out.push(("report", rt));
    let mut rt = home_ready(size);
    open_sheet(&mut rt, || {});
    out.push(("sheet", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::ticket::open(st, "t-38".into()));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if !matches!(t.read, crate::ui::ticket::Read::Loading)),
    );
    settled(&mut rt);
    let page = crate::ui_tests::read(&mut rt, |st| *st.nav.top());
    out.push(("ticket", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::ticket::open(st, "t-38".into()));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if !matches!(t.read, crate::ui::ticket::Read::Loading)),
    );
    rt.update(move |st, _| {
        crate::ui::ticket_sheet::open(
            st,
            page,
            "t-38".into(),
            crate::ui::ticket_sheet::Which::Unpark,
        )
    });
    settled(&mut rt);
    out.push(("ticket-sheet", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::new_channel::open(st));
    settled(&mut rt);
    out.push(("new-channel", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| {
        crate::ui::push(
            st,
            Screen::NoPost(crate::ui::no_post::NoPost { post: 9999 }),
        )
    });
    settled(&mut rt);
    out.push(("no-post", rt));
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::tickets::open(st));
    until(&mut rt, crate::ui::tickets::settled);
    settled(&mut rt);
    out.push(("tickets", rt));
    // Not offered on iPhone until it is measured there.
    if size != PHONE {
        let mut rt = home_ready(size);
        rt.update(|st, _| crate::ui::pages::open(st));
        until(&mut rt, crate::ui::pages::settled);
        settled(&mut rt);
        out.push(("pages", rt));
    }
    let mut rt = home_ready(size);
    rt.update(|st, _| {
        crate::ui::shelf::toggle(
            st,
            crate::client::shelf::Of::Channel(crate::client::topics::Channel::Work(
                "identities".into(),
            )),
            "identities".into(),
        )
    });
    until(&mut rt, crate::ui::shelf::settled);
    settled(&mut rt);
    out.push(("shelf", rt));
    out
}

/// Rune's chrome insets as a Mac window reports them: the buttons' room at the leading edge
/// and, while full screen shows the menu bar, `top` points at the top.
fn mac_window(rt: &mut Runtime<State>, top: f32) {
    let mut insets = rt.chrome_insets();
    insets.leading = 67.0;
    rt.set_chrome_insets(insets.with_top(top));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

/// Every element of the whole laid-out tree, the screen's own content included, that draws text
/// or takes focus and is drawn in the band at the top of the window, `width` wide and `band` high
/// (D-430-3, D-430-4): the part its ancestors' clips leave visible counts, so a list's entry
/// scrolled up under its viewport's top is not in the band. The window-band itself is empty. Only on the image screen is its own page
/// (the `stack-page-` container holding `image-bar`), which holds the picture that draws under
/// the band by design (D-430-1), named and left out; the controls and text on it are not. A page
/// container of any other screen is checked like the rest.
fn in_the_band(elements: &[ElementInfo], width: f32, band: f32, image: bool) -> Vec<String> {
    let image_page = image
        .then(|| {
            elements
                .iter()
                .find(|e| e.key.as_deref() == Some("image-bar"))
        })
        .flatten()
        .map(|bar| bar.path.clone());
    elements
        .iter()
        .filter(|e| !e.exiting && (e.text.is_some() || e.focusable))
        .filter(|e| {
            let key = e.key.as_deref().unwrap_or("");
            let its_page = key.starts_with("stack-page-")
                && image_page
                    .as_ref()
                    .is_some_and(|bar| bar.starts_with(&format!("{}/", e.path)));
            key != "window-band" && !its_page
        })
        // What an ancestor's clip hides is not drawn: a channel's list scrolled under its header
        // keeps its rows' places above the list, and those are not in the band.
        .filter(|e| overlap(e.visible, [0.0, 0.0, width, band]))
        .map(|e| format!("{:?} {:?} at {}", e.key, e.rect, e.path))
        .collect()
}

#[test]
fn the_band_check_reaches_a_focusable_element_inside_a_screens_content() {
    let rt = home_ready(WIDE);
    let mut all = crate::ui_tests::on_screen(&rt);
    assert!(
        in_the_band(&all, WIDE.0, 28.0, false).is_empty(),
        "a real Home is clear"
    );
    let inside = all
        .iter()
        .find(|e| e.key.as_deref() == Some("home-list"))
        .expect("Home's list, a descendant of the screen")
        .clone();
    let screen = all
        .iter()
        .find(|e| e.key.as_deref() == Some("screen"))
        .expect("the screen")
        .path
        .clone();
    assert!(
        inside.path.starts_with(&format!("{screen}/")),
        "inside the screen"
    );
    let mut stray = inside;
    stray.key = Some("stray".into());
    stray.focusable = true;
    stray.rect = [100.0, 10.0, 50.0, 20.0];
    stray.visible = stray.rect;
    all.push(stray);
    let found = in_the_band(&all, WIDE.0, 28.0, false);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("stray"), "{found:?}");
    // The same element scrolled out of its viewport is not drawn there.
    all.last_mut().expect("the stray").visible = [100.0, 77.0, 50.0, 0.0];
    assert!(in_the_band(&all, WIDE.0, 28.0, false).is_empty());
    all.last_mut().expect("the stray").visible = [100.0, 10.0, 50.0, 20.0];

    // A focusable page container of a screen that is not the image is not exempt (D-430-3).
    let mut page = all.pop().expect("the stray");
    page.key = Some("stack-page-s9".into());
    all.push(page);
    let found = in_the_band(&all, WIDE.0, 28.0, false);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("stack-page-s9"), "{found:?}");
    // The image's own page is the one exemption: it holds `image-bar` and so is left out.
    let mut bar = all.pop().expect("the page");
    bar.path = "x/stack-page-s9".into();
    let mut under = bar.clone();
    under.key = Some("image-bar".into());
    under.path = "x/stack-page-s9/image-bar".into();
    under.focusable = false;
    under.text = None;
    all.push(bar);
    all.push(under);
    assert!(in_the_band(&all, WIDE.0, 28.0, true).is_empty());
    assert_eq!(in_the_band(&all, WIDE.0, 28.0, false).len(), 1);
}

#[test]
fn no_screen_draws_anything_in_the_band_at_600_and_1200() {
    big_stack(no_screen_draws_anything_in_the_band);
}

fn no_screen_draws_anything_in_the_band() {
    // The window as it is, and with full screen's menu bar revealed above the content.
    for (top, band) in [(0.0, 28.0), (40.0, 40.0)] {
        for size in [(600.0, 800.0), WIDE] {
            let screens = every_screen(size);
            let shown: Vec<&str> = screens.iter().map(|(n, _)| *n).collect();
            assert_eq!(shown.len(), 32, "every Screen variant: {shown:?}");
            for (name, mut rt) in screens {
                mac_window(&mut rt, top);
                let opened = crate::ui_tests::read(&mut rt, |st| match st.top() {
                    Screen::Act(_) => "act",
                    Screen::Channel(_) => "channel",
                    Screen::Field(_) => "field",
                    Screen::Home(_) => "home",
                    Screen::Image(_) => "image",
                    Screen::Recent(_) => "recent",
                    Screen::Notifications(_) => "notifications",
                    Screen::Pages(_) => "pages",
                    Screen::Passkey(_) => "passkey",
                    Screen::Picture(_) => "picture",
                    Screen::Report(_) => "report",
                    Screen::Search(_) => "search",
                    Screen::Section(_) => "section",
                    Screen::Session(_) => "session",
                    Screen::Setting(_) => "setting",
                    Screen::Settings(_) => "settings",
                    Screen::SkillSelections(_) => "skill-selections",
                    Screen::SkillText(_) => "skill-text",
                    Screen::SkillsSettings(_) => "skills-settings",
                    Screen::Stub(_) => "stub",
                    Screen::System(_) => "system",
                    Screen::Thread(_) => "thread",
                    Screen::Hidden(_) => "hidden",
                    Screen::Sheet(_) => "sheet",
                    Screen::Shelf(_) => "shelf",
                    Screen::Ticket(_) => "ticket",
                    Screen::TicketSheet(_) => "ticket-sheet",
                    Screen::NewChannel(_) => "new-channel",
                    Screen::NoPost(_) => "no-post",
                    Screen::TextFile(_) => "text-file",
                    Screen::Tickets(_) => "tickets",
                });
                // From 900 points Home is the left column, with General open beside it.
                let beside = name == "home" && size.0 >= crate::ui::WIDE;
                let expected = match name {
                    _ if beside => "channel",
                    // The Reports tab is System's.
                    "reports" => "system",
                    _ => name,
                };
                assert_eq!(opened, expected, "the screen opened at {size:?}");
                let image = name == "image";
                // The image covers the window with the buttons over it (D-430-1): it has no
                // band, and only what it draws on top of the picture stays clear of them.
                assert_eq!(has(&rt, "window-band"), !image, "{name} at {size:?}");
                let all = crate::ui_tests::on_screen(&rt);
                let seen = all
                    .iter()
                    .filter(|e| e.text.is_some() || e.focusable)
                    .count();
                let found = in_the_band(&all, size.0, band, image);
                assert!(
                    found.is_empty(),
                    "{name} at {size:?}, top {top}: in the band: {found:?}"
                );
                assert!(seen > 0, "{name} at {size:?} drew nothing");
            }
        }
    }
}

#[test]
fn the_phone_has_no_band_on_any_screen_and_its_content_starts_at_the_top() {
    big_stack(the_phone_has_no_band);
}

fn the_phone_has_no_band() {
    let mut layout = String::new();
    let mut raw = Vec::new();
    for (name, rt) in every_screen(PHONE) {
        assert!(!has(&rt, "window-band"), "{name}");
        let [_, y, _, _] = rect(&rt, "screen");
        assert_eq!(y, 0.0, "{name}");
        match name {
            "image" => assert_eq!(rect(&rt, "image-bar")[1], 0.0),
            // The large title (t-786) is centred on the gear's 44 point target, 2 points down.
            "home" => assert_eq!(rect(&rt, "home-title")[1].round(), 7.0, "the large title"),
            _ => {}
        }
        layout.push_str(&layout_of(name, &rt));
        raw.push((name, raw_of(&rt)));
    }
    // Every text and control of every screen sits where it did before the band existed. Linux's
    // image viewer has a text save button instead of Apple's share glyph, so it keeps its own
    // layout. Both layouts are rewritten with UPDATE_SCREENS=1 on their respective platforms.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("screens")
        .join(if cfg!(target_os = "linux") {
            "phone-layout-linux.txt"
        } else {
            "phone-layout.txt"
        });
    if std::env::var_os("UPDATE_SCREENS").is_some() {
        std::fs::write(&path, &layout).unwrap();
        return;
    }
    let kept = std::fs::read_to_string(&path).expect("run with UPDATE_SCREENS=1");
    if let Some(report) = layout_difference(&kept, &layout, &raw) {
        panic!("{report}");
    }
}

/// What a failed layout comparison prints, or `None` when the layouts match. A line one layout
/// lacks counts as a difference, so a layout that only gains or loses trailing lines is reported
/// with its blocks too.
fn layout_difference(kept: &str, layout: &str, raw: &[(&str, String)]) -> Option<String> {
    let (k, n): (Vec<_>, Vec<_>) = (kept.lines().collect(), layout.lines().collect());
    let i = (0..k.len().max(n.len())).find(|&i| k.get(i) != n.get(i))?;
    // The whole block around the first difference, kept and now, so a failure under the full
    // suite shows what stands where the kept line is (t-1190).
    let block = |s: &str| {
        s.lines()
            .enumerate()
            .skip(i.saturating_sub(20))
            .take(41)
            .map(|(n, l)| format!("{:5} {l}\n", n + 1))
            .collect::<String>()
    };
    let now = n.get(i).copied().unwrap_or("");
    // Past the end of the layout, the screen is the last one it has.
    let screen = n
        .get(i)
        .or(n.last())
        .and_then(|l| l.split(' ').next())
        .unwrap_or("");
    let tree = raw
        .iter()
        .find(|(name, _)| *name == screen)
        .map_or("", |(_, t)| t.as_str());
    Some(format!(
        "the phone layout changed at line {}:\n kept {}\n  now {now}\n--- kept\n{}--- now\n{}\
         --- every element of {screen}, shown or not\n{tree}",
        i + 1,
        k.get(i).copied().unwrap_or(""),
        block(kept),
        block(layout)
    ))
}

#[test]
fn a_layout_that_only_gains_or_loses_trailing_lines_is_reported_with_its_blocks_and_tree() {
    let kept: String = (0..50).map(|i| format!("a {i}\n")).collect();
    let raw = [
        ("a", "TREE-OF-A\n".to_string()),
        ("b", "TREE-OF-B\n".to_string()),
    ];
    assert_eq!(layout_difference(&kept, &kept, &raw), None);
    // A line gained at the end.
    let gained = format!("{kept}b extra\n");
    let r = layout_difference(&kept, &gained, &raw).expect("a gained line differs");
    assert!(r.contains("line 51"), "{r}");
    assert!(r.contains("--- kept\n") && r.contains("--- now\n"), "{r}");
    assert!(
        r.contains("   51 b extra"),
        "the new line is in the now block: {r}"
    );
    assert!(
        r.contains("   31 a 30"),
        "20 lines before the difference: {r}"
    );
    assert!(
        r.contains("TREE-OF-B"),
        "the tree of the screen that gained it: {r}"
    );
    // A line lost at the end: the tree is the last screen the layout still has.
    let lost: String = kept.lines().take(49).map(|l| format!("{l}\n")).collect();
    let r = layout_difference(&kept, &lost, &raw).expect("a lost line differs");
    assert!(r.contains("line 50") && r.contains("   50 a 49"), "{r}");
    assert!(r.contains("TREE-OF-A"), "{r}");
    // A difference in the middle is found as before.
    let changed = kept.replace("a 10\n", "a ten\n");
    let r = layout_difference(&kept, &changed, &raw).expect("a changed line differs");
    assert!(r.contains("line 11") && r.contains("now a ten"), "{r}");
}

/// The position, size and text of every text, control and keyed element (the image among them)
/// of a screen, one per line.
fn layout_of(name: &str, rt: &Runtime<State>) -> String {
    let mut out = String::new();
    for e in crate::ui_tests::on_screen(rt) {
        if !(e.text.is_some() || e.focusable || e.key.is_some()) {
            continue;
        }
        let [x, y, w, h] = e.rect;
        out.push_str(&format!(
            "{name} {} {x:.1} {y:.1} {w:.1} {h:.1} {:?}\n",
            e.key.as_deref().unwrap_or("-"),
            e.text.as_deref().unwrap_or("")
        ));
    }
    out
}

/// Every element of a screen as Rune lists it, shown or not, with its index, parent, whether it
/// exits, its opacity and its rects: what a failed layout comparison prints (t-1190).
fn raw_of(rt: &Runtime<State>) -> String {
    let mut out = String::new();
    for (i, e) in rt.elements().iter().enumerate() {
        out.push_str(&format!(
            "{i:4} parent {:?} {} exiting {} opacity {:.2} rect {:?} visible {:?} target {:?} {:?} {}\n",
            e.parent,
            e.key.as_deref().unwrap_or("-"),
            e.exiting,
            e.opacity,
            e.rect,
            e.visible,
            e.target,
            e.text.as_deref().unwrap_or(""),
            e.path,
        ));
    }
    out
}

#[test]
fn the_mac_image_screen_keeps_its_close_control_clear_of_the_window_controls() {
    for size in [(600.0, 800.0), WIDE] {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, size, 500);
        image_open(&mut rt);
        assert!(
            !has(&rt, "window-band"),
            "the image covers the whole window at {size:?}"
        );
        assert_eq!(rect(&rt, "image-bar")[1], 0.0);
        let back = rect(&rt, "back");
        for l in Chrome::DEFAULT
            .traffic_light_rects()
            .expect("the Mac's buttons")
        {
            assert!(
                !overlap(back, l),
                "back {back:?} is under the button at {l:?} at {size:?}"
            );
        }
    }
}

/// Opens the role sheet and returns once its read has landed and its frames have run: the
/// read is on another thread and frames take no real time, so they alone would not wait (t-1029).
/// `waiting` is called each time the wait finds the sheet still loading, and only there.
fn open_sheet(rt: &mut Runtime<State>, waiting: impl Fn()) {
    rt.update(|st, _| crate::ui::sheet::open(st, "surveyor"));
    // What the sheet's tests used to settle on: these take no real time.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    until(rt, |st| {
        let ready = crate::ui::sheet::settled(st);
        if !ready {
            waiting();
        }
        ready
    });
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

/// The sheet's read is held through the 30 frames the sheet used to settle on, and released only
/// from inside `open_sheet`'s wait, so the test does not depend on timing. A helper without the
/// wait returns with the sheet loading and the release never made, and fails.
#[test]
fn the_sheet_screen_waits_for_a_late_read() {
    let fake = Arc::new(Fake::console());
    let mut rt =
        crate::ui_tests::runtime(&fake, crate::ui_tests::kept(crate::ui_tests::KEPT), PHONE);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, crate::ui_tests::home_settled);
    fake.hold_reads("/api/roles/surveyor");
    let released = std::cell::Cell::new(false);
    open_sheet(&mut rt, || {
        released.set(true);
        fake.release_reads();
    });
    assert!(
        released.get(),
        "open_sheet returned without waiting for the held read"
    );
    assert!(crate::ui_tests::read(&mut rt, crate::ui::sheet::settled));
}
