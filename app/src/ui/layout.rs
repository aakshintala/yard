//! The app shell’s narrow and wide layouts and About sheet.

use super::*;

/// Opens the About sheet: from the app's menu on the Mac, from the version at the foot of
/// Settings, and from Home's warning.
pub(crate) fn open_about(st: &mut State) {
    st.about = true;
}

/// The About sheet: the app's version, the commit it was built from, and the day its profile
/// ends.
fn about_sheet(st: &State, k: &Kit, width: f32, layer: &mut Vec<El>) {
    let line = |s: String, key: &str| text(s).font(k.ty.ui).color(k.c.text_base).wrap().key(key);
    let mut body = col().gap(8.0).px(16.0).pb(16.0).child(line(
        format!("Version {}", st.device.info.version),
        "about-version",
    ));
    body = body.child(line(
        format!(
            "Commit {}",
            st.device.info.commit.as_deref().unwrap_or("not recorded")
        ),
        "about-commit",
    ));
    if let Some(p) = profile::about_line(st.device.profile, (st.device.now)(), st.device.zone) {
        body = body.child(line(p, "about-profile"));
    }
    Dialog::new("about", "About Yard")
        .open(st.about)
        .width(width.min(360.0) - 32.0)
        .fit()
        .child(body)
        .on_close(|st: &mut State| st.about = false)
        .build(k, layer);
}

/// The height of the Mac's title bar band, which holds the window's close, minimise and zoom
/// buttons where the content runs under the title bar (Rune's default `Chrome`).
const TITLE_BAND: f32 = 28.0;

/// The room at the top of the window that the window's own controls take on the Mac: the
/// larger of the title bar band where they sit over the content, the titlebar Rune draws, and
/// the full-screen menu bar while it is revealed. 0 on the iPhone.
fn controls_band(st: &State, cx: &Cx<State>) -> f32 {
    if st.device.phone {
        return 0.0;
    }
    let chrome = cx.chrome_insets();
    let lights = if cx.titlebar_inset() > 0.0 {
        TITLE_BAND
    } else {
        0.0
    };
    chrome.top.max(chrome.height).max(lights)
}

pub(crate) fn view(st: &State, cx: &mut Cx<State>) -> El {
    #[cfg(any(target_os = "ios", test))]
    daily_speed::capture(st);
    display_names::set(home::nav_now(st));
    super::skills::set(st);
    mark::set_retired(home::nav_now(st));
    post_actions::show(st);
    super::code::show(st);
    // Text follows the device's text size times the app's own (app.md, Accessibility, Text size).
    let device_scale = cx.system_text_scale();
    text_size::set_plain(st.device.text_size as f32 / 100.0);
    bar::set_solid(cx.system_reduced_transparency());
    let dark = theme::dark(st.theme, cx.system_dark());
    let k = text_size::kit(dark, device_scale, st.text_size);
    let [safe_top, right, bottom, left] = cx.safe_area();
    // An image opened at full size covers the window, on Rune's stack, at any width, with the
    // window's controls over it as in an image viewer (D-430-1); its bar keeps clear of them.
    // Every other screen starts below the band that holds them, which drags the window.
    let full = matches!(st.top(), Screen::Image(_));
    // A text file covers the window too, but starts below the band like any other screen.
    let covers = covers(st.top());
    thread::pages::show(st, &k);
    let band = controls_band(st, cx);
    let top = if full { safe_top } else { safe_top.max(band) };
    let width = cx.window_size().0 - left - right;
    st.width.set(width);
    thread::menu::window(width);
    let height = cx.window_size().1 - top - bottom.max(cx.keyboard_inset());
    let device = Device {
        pane: [width, height],
        controls: if st.device.phone {
            0.0
        } else {
            cx.titlebar_inset()
        },
        band,
        unsaved: st.unsaved,
        reduced_motion: cx.is_reduced_motion(),
        text_size: st.text_size,
        theme: st.theme,
        formatting: st.formatting,
        new_thread: st.new_thread,
        system_panel: st.system_panel.shown(),
        picking: st.picking.as_ref().map(|p| p.to),
        boxed: phone_box::Focus {
            on: st.boxed,
            menu: st.plus,
            tall: cx.window_size().1,
        },
        ..st.device.clone()
    };
    let (inner, to) = match st.screen(*st.nav.root()) {
        Screen::Home(home) if width >= WIDE && !covers => wide(st, home, width, &k, &device),
        _ => (
            narrow(st, &k, &device, cx.keyboard_inset() > 0.0),
            narrow_target(st),
        ),
    };
    // On the iPhone the keyboard covers the foot of the window: what is drawn sits above it.
    let body = col()
        .key("screen")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom.max(cx.keyboard_inset()))
        .pl(left)
        .fill(k.c.bg_base)
        // A drop that no box under the pointer takes goes to the box on screen (D-320-1).
        .on_drop_files(move |st: &mut State, paths, tx| attach::dropped(st, to, paths, tx))
        .child(inner);
    let body = match attach::notice_view(st, &k) {
        Some(notice) => body.child(notice),
        None => body,
    };
    let body = if st.updating > 0 {
        body.child(
            col().pin(Some(16.0), None, Some(16.0), Some(24.0)).child(
                text(crate::client::updating::LINE)
                    .w_full()
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap()
                    .min_w(0.0)
                    .px(14.0)
                    .py(10.0)
                    .radius(10.0)
                    .fill(k.c.bg_deep)
                    .border(1.0, k.c.border_muted)
                    .role("status")
                    .key("updating"),
            ),
        )
    } else {
        body
    };
    let mut layer = Vec::new();
    if !full && band > 0.0 {
        // Nothing is drawn in the band; a press there moves the window, even when the safe
        // area alone already clears the buttons.
        layer.push(
            el().key("window-band")
                .pin(Some(0.0), Some(0.0), Some(0.0), None)
                .h(top)
                .window_drag(),
        );
    }
    about_sheet(st, &k, cx.window_size().0, &mut layer);
    search::picker(st, &k, width, cx, &mut layer);
    tickets::picker(st, &k, width, cx, &mut layer);
    phone_box::menu(st, &k, &mut layer);
    mac_box::layer(st, &k, cx, &mut layer);
    model_pick::menu(st, &k, &mut layer);
    pause::layer(st, &k, width, &mut layer);
    placement::layer(st, &k, width, &mut layer);
    ticket::edit::layer(st, &k, cx, &mut layer);
    ticket::picks::layer(st, &k, cx, &mut layer);
    ticket::actions::layer(st, &k, cx, &mut layer);
    hide::layer(st, &k, &mut layer);
    new_thread::layer(st, &k, &mut layer);
    shelf::layer(st, &k, &mut layer);
    post_actions::layer(st, &k, cx, &mut layer);
    destination_picker::layer(st, &k, cx, &mut layer);
    thread::history::layer(st, &k, cx.window_size().1, &mut layer);
    cards::layer(st, &k, &mut layer);
    thread::pages::layer(st, &k, cx, top, &mut layer);
    thread::menu::layer(st, &k, cx, &mut layer);
    thread::bar::moving::layer(st, &k, &mut layer);
    setting::layer(st, &k, &mut layer);
    moved::sheet(st, &k, cx.window_size().0, &mut layer);
    signin::sheet(st, &k, cx.window_size().0, &mut layer);
    thread::rail::layer(st, &k, cx, &mut layer);
    system_panel::layer(st, &k, cx, &mut layer);
    thread::subscribers::layer(st, &k, cx, &mut layer);
    enrol::sheet(st, &k, cx.window_size().0, &mut layer);
    pages::layer(
        st,
        &k,
        cx.window_size(),
        [top, right, bottom, left],
        &mut layer,
    );
    rune_kit::root(body, layer)
}

/// The box a drop goes to with one screen drawn: the thread's reply box, else the channel's
/// new-thread box.
pub(super) fn narrow_target(st: &State) -> Option<attach::Target> {
    match st.top() {
        Screen::Thread(t) => Some(attach::Target::Reply(t.id)),
        Screen::Channel(_) => Some(attach::Target::NewThread),
        _ => None,
    }
}

/// Whether the screen on top covers the window, so it is drawn alone at any width: the address
/// field, an image at full size, or a text file.
fn covers(top: &Screen) -> bool {
    matches!(
        top,
        Screen::Field(_) | Screen::Image(_) | Screen::TextFile(_)
    )
}

/// Which of `above`, the screens over Home, a wide window draws in its main column: the last
/// that takes neither the rail nor the ticket's card. With none, Home's own page is there.
fn place_at(above: &[&Screen]) -> Option<usize> {
    above
        .iter()
        .rposition(|s| !self::rail(s) && !ticket_card(s))
}

/// The screen drawn as the page: the one on top, or on a wide window the one in the main
/// column, which a thread or a ticket's card stands beside.
pub(super) fn main_screen(st: &State) -> &Screen {
    let home = matches!(st.screen(*st.nav.root()), Screen::Home(_));
    if !home || st.width.get() < WIDE || covers(st.top()) {
        return st.top();
    }
    let above: Vec<&Screen> = st.open().skip(1).collect();
    place_at(&above).map_or_else(|| st.screen(*st.nav.root()), |i| above[i])
}

/// One screen at a time on Rune's stack, which slides and pops by the edge swipe. While the
/// keyboard is up, for any box or field, the bottom bar is hidden.
fn narrow(st: &State, k: &Kit, device: &Device, keyboard: bool) -> El {
    let below = |id: &u64| st.nav.entries().first() != Some(id) && st.nav.entries().contains(id);
    let stack = NavigationStack::new("stack", &st.nav)
        .page(|id| {
            NavigationPage::new(
                format!("s{id}"),
                "",
                draw(st, st.screen(*id), k, below(id), device),
            )
            .hide_bar(true)
            .background(k.c.bg_base)
            .initial_focus(match st.screen(*id) {
                // Search opens with its field in focus.
                Screen::Search(_) => "search-field",
                _ if st.nav.top() == id => st
                    .opened_focus
                    .filter(|(at, _)| *at == st.nav.focus_generation())
                    .map_or("", |(_, key)| key),
                _ => "",
            })
        })
        .bind(|st: &mut State| &mut st.nav)
        .build(k);
    // The bottom bar is on every screen under 900 points but the address field (Amendment
    // 2026-12-08 (21)); it stays while the screens slide.
    // While iPhone's box is focused, or any field has the keyboard up (app.md, The reply box),
    // the bar is hidden and the stack takes its room; the tree keeps its shape so the box
    // keeps its focus (app.md, The box on iPhone).
    // From 900 points a full-size image has no bottom bar: it takes the height the bar would
    // keep clear (app.md, Files on a post in the app), and the rule follows the width, so a resize
    // across 900 adds or removes the bar with the image where it is.
    // A text file's screen is the same (app.md, Files on a post in the app).
    let file_wide =
        device.pane[0] >= WIDE && matches!(st.top(), Screen::Image(_) | Screen::TextFile(_));
    let bar = if file_wide {
        None
    } else {
        needs::phone_bar(st, k).or_else(|| bar::view(st, k))
    };
    let hidden = bar.is_some() && (keyboard || phone_box::hides_bar(st));
    match bar {
        // The bar floats: out of flow, pinned to the foot over the stack. The stack keeps the
        // bar's height clear below it, so a thread's reply box and a list's last line are not
        // under the panel.
        Some(bar) => col()
            .w_full()
            .h_full()
            .child(
                col()
                    .key("screen-area")
                    .w_full()
                    .h_full()
                    .pb(if hidden {
                        0.0
                    } else {
                        bar::clear(k, device.pane[0])
                    })
                    .child(stack),
            )
            .children((!hidden).then(|| bar.pin(Some(0.0), None, Some(0.0), Some(0.0)))),
        None => stack,
    }
}

/// Home's parts as the left column, the place picked in the main column, and the open thread
/// in the rail; and the box a drop goes to: the rail thread's, else the channel's.
fn wide(
    st: &State,
    home: &home::Home,
    width: f32,
    k: &Kit,
    device: &Device,
) -> (El, Option<attach::Target>) {
    let above: Vec<&Screen> = st.open().skip(1).collect();
    let rail = above.last().copied().filter(|s| self::rail(s));
    // A ticket opened from the Tickets list is a second card beside it, until it is opened as a
    // page; a thread in the rail takes its place.
    let card = above.last().copied().filter(|s| ticket_card(s));
    let at = place_at(&above);
    let place = at.map(|i| above[i]);
    let side = rail.or(card);
    let left = st.widths.left();
    split::set_solo(solo(st));
    // The side pane is its card and the room right of it (`CARD_GAP`); the widths are the cards'.
    // A ticket's card is always beside its list; a thread's only while the window has room.
    let side_card = side.map_or(0.0, |s| {
        if ticket_card(s) {
            st.widths.ticket(width)
        } else if matches!(s, Screen::Sheet(_)) && sheet_over_thread(st).is_none() {
            st.widths.sheet(width)
        } else if st.widths.beside(width) && !solo(st) {
            st.widths.thread(width)
        } else {
            0.0
        }
    });
    // What a pane is drawn in: its card's width.
    let drawn_width = if side_card > 0.0 {
        width - left - side_card - 2.0 * CARD_GAP
    } else {
        width - left - CARD_GAP
    };
    let side_inner = side_card;
    // Each pane draws its own header and the line under it from its card (`card`).
    let main_device = Device {
        card: Some(st.cards[0].clone()),
        ..device.clone()
    };
    let side_device = Device {
        card: Some(st.cards[1].clone()),
        ..device.clone()
    };
    let on_system = matches!(place, Some(Screen::System(_)));
    // A place opened over another, as Your picture over Settings, goes back to it.
    let main = match (place, at) {
        (Some(s @ (Screen::Tickets(_) | Screen::Pages(_))), Some(i)) => {
            // The list folds, and a page is laid out, by the card it is drawn in, not the window.
            let own = Device {
                pane: [drawn_width, device.pane[1]],
                ..main_device
            };
            draw(st, s, k, i > 0, &own)
        }
        (Some(s @ (Screen::Settings(_) | Screen::SkillSelections(_))), Some(i)) => {
            // "Theme" and a skill's choices pick their control by the card they are drawn in; no
            // side card shows beside it.
            let own = Device {
                pane: [width - left - CARD_GAP, device.pane[1]],
                ..main_device
            };
            draw(st, s, k, i > 0, &own)
        }
        (Some(s @ Screen::System(sys)), Some(i))
            if sys.kept.tab == super::system_tabs::Tab::Reports
                || (side_card > 0.0 && matches!(side, Some(Screen::Report(_)))) =>
        {
            // Fit chart labels to the actual card, including a resized sidebar and an open
            // report. `system_page::content` takes a window width with the default sidebar.
            // Hidden rail screens do not take space from System's card.
            let card_width = if side_card > 0.0 && matches!(side, Some(Screen::Report(_))) {
                drawn_width
            } else {
                width - left - CARD_GAP
            };
            let window = card_width + split::LEFT;
            let own = Device {
                pane: [
                    if window >= super::WIDE {
                        window
                    } else {
                        card_width
                    },
                    device.pane[1],
                ],
                ..main_device
            };
            draw(st, s, k, i > 0, &own)
        }
        (Some(s), Some(i)) => draw(st, s, k, i > 0, &main_device),
        _ => home::view_main(home, k, &main_device),
    };
    // System, and Settings with the screens it opens, fill the main column; an open thread is
    // kept but not drawn while they show (console-api.md, System and Moving about). A standing
    // report opened from System's Reports tab does show.
    let settings = above.iter().any(|s| matches!(s, Screen::Settings(_)));
    let system = settings || (on_system && !matches!(side, Some(Screen::Report(_))));
    let to = match (rail, place) {
        (Some(Screen::Thread(t)), _) if !system => Some(attach::Target::Reply(t.id)),
        (_, Some(Screen::Channel(_))) => Some(attach::Target::NewThread),
        _ => None,
    };
    // Each pane is the row's height and may shrink to it, so side by side they share the
    // window's top and foot (t-735); a pane scrolls inside, never grows the row.
    let mut middle = el()
        .key("main")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .child(framed(
            k,
            "main-card",
            main,
            // Only the channel's post rows fill over the card's sides (t-1050).
            if matches!(place, Some(Screen::Channel(_))) {
                CARD_BORDER
            } else {
                0.0
            },
        ));
    let mut out = row()
        .w_full()
        .h_full()
        .child(home::column(home, k, &st.device).w(left).min_h(0.0));
    let mut beside = None;
    if let (Some(t), false) = (side, system) {
        let is_card = ticket_card(t);
        let inner = if is_card {
            let own = Device {
                pane: [side_inner, device.pane[1]],
                ..side_device
            };
            draw(st, t, k, false, &own)
        } else {
            draw(st, t, k, true, &side_device)
        };
        let drawn = el()
            .key(if is_card { "card" } else { "rail" })
            .h_full()
            .min_h(0.0)
            .fill(k.c.bg_base)
            .child(framed(k, "side-card", inner, 0.0));
        if side_card > 0.0 {
            let w = side_card + CARD_GAP;
            beside = Some((drawn.w(w), width - w - CARD_GAP / 2.0));
        } else {
            middle = middle.child(drawn.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)));
        }
    }
    out = out.child(middle);
    // Both panes are built: a scrolling area one did not draw no longer holds its line.
    st.cards[0].settle();
    st.cards[1].settle();
    let mut handles = vec![split::left_handle(k, &st.widths, width, left)];
    if let Some((drawn, x)) = beside {
        out = out.child(drawn);
        // A sheet narrower than a thread may be has no boundary to drag.
        if st.widths.beside(width) {
            handles.push(if rail.is_some() {
                split::thread_handle(k, &st.widths, width, x)
            } else {
                split::ticket_handle(k, &st.widths, width, x)
            });
        }
    }
    // The handles come last, so they lie over the panes they divide.
    (out.children(handles), to)
}

/// The room between a card and the window's edge, and between two cards; the left column
/// meets the first card with none, as it sits flat on the base.
pub(super) const CARD_GAP: f32 = 8.0;
/// A card's corners (console-api.md, "A card").
const CARD_RADIUS: f32 = 14.0;

/// A content pane from 900 points, as a card on the window's base (console-api.md, The Mac's
/// shell, "A card"): a hairline border and corners of 14, the pane clipped to them. The holder
/// keeps the pane's own rect, so the widths that drag are the pane's, gap included.
fn framed(k: &Kit, key: &str, pane: El, inset: f32) -> El {
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .pt(CARD_GAP)
        .pr(CARD_GAP)
        .pb(CARD_GAP)
        .child(
            col()
                .key(key)
                .w_full()
                .h_full()
                .min_h(0.0)
                .min_w(0.0)
                .fill(k.c.bg_base)
                .radius(CARD_RADIUS)
                .border(CARD_BORDER, k.c.border_muted)
                .clip_rounded(CARD_RADIUS)
                // The border takes no layout room, and a channel's post rows fill their own
                // surface (a swipe row does), so that pane sits inside its sides rather than over
                // them (t-1050). The header and composer leave the top and foot clear.
                .px(inset)
                .child(pane),
        )
}

/// A card's hairline, which its pane sits inside.
const CARD_BORDER: f32 = 1.0;
