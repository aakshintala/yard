//! The card a content pane is drawn as from 900 points (console-api.md, The Mac's shell, "A
//! card" and "Two cards"), and the panes that stay as they were below it (t-1016).

use std::sync::Arc;

use rune::Runtime;

use crate::fixtures::Fake;
use crate::fixtures::system::SYSTEM;
use crate::ui::{Screen, State, card::HEAD};
use crate::ui_tests::{PHONE, WIDE, compare, has, home_ready, read, rect, until};

/// A pane under test: the screen open, its card's key and its header line's.
struct Pane {
    name: &'static str,
    rt: Runtime<State>,
    card: &'static str,
    rule: &'static str,
}

/// The window the scroll tests use: short, so each pane's content runs past its foot.
const SHORT: (f32, f32) = (1200.0, 420.0);

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

fn channel(size: (f32, f32)) -> Pane {
    let fake = Arc::new(Fake::console());
    let rt = crate::ui::channel::tests::opened(&fake, size, "channel-identities");
    Pane {
        name: "channel",
        rt,
        card: "main-card",
        rule: "main-rule",
    }
}

/// The channel with its thread open on top, measured once the channel has narrowed.
fn thread(size: (f32, f32)) -> Pane {
    let mut pane = channel(size);
    pane.rt.click("entry-75");
    until(
        &mut pane.rt,
        |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, crate::ui::thread::Read::Ready(_))),
    );
    frames(&mut pane.rt, 60);
    Pane {
        name: "thread",
        card: "side-card",
        rule: "side-rule",
        ..pane
    }
}

fn tickets(size: (f32, f32)) -> Pane {
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::tickets::open(st));
    until(&mut rt, crate::ui::tickets::settled);
    Pane {
        name: "tickets",
        rt,
        card: "main-card",
        rule: "main-rule",
    }
}

/// Tickets with a ticket opened from its list, read: a second card beside the list.
fn ticket(size: (f32, f32)) -> Pane {
    let mut pane = tickets(size);
    pane.rt.click("tickets-row-t-55");
    until(&mut pane.rt, |st| {
        matches!(st.top(), Screen::Ticket(t)
            if t.id == "t-55" && !matches!(t.read, crate::ui::ticket::Read::Loading))
    });
    frames(&mut pane.rt, 60);
    Pane {
        name: "ticket",
        card: "side-card",
        rule: "side-rule",
        ..pane
    }
}

fn system(size: (f32, f32)) -> Pane {
    let (_, rt) = crate::ui::system_tests::system(SYSTEM, size);
    Pane {
        name: "system",
        rt,
        card: "main-card",
        rule: "main-rule",
    }
}

fn settings(size: (f32, f32)) -> Pane {
    let mut rt = home_ready(size);
    rt.update(|st, _| crate::ui::settings::open(st));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
    );
    Pane {
        name: "settings",
        rt,
        card: "main-card",
        rule: "main-rule",
    }
}

/// Inbox: on the Mac the main pane, opened from Home's Inbox row.
fn inbox(size: (f32, f32)) -> Pane {
    let mut rt = home_ready(size);
    crate::ui_tests::inbox(&mut rt);
    frames(&mut rt, 30);
    Pane {
        name: "inbox",
        rt,
        card: "main-card",
        rule: "main-rule",
    }
}

/// Every pane, opened in a window of `size`.
fn panes(size: (f32, f32)) -> Vec<Pane> {
    vec![
        channel(size),
        thread(size),
        tickets(size),
        system(size),
        settings(size),
        inbox(size),
    ]
}

/// Every pane that is a card from 900 points: [`panes`] and a ticket beside the Tickets list.
/// (Under 900 a ticket is a page, drawn as `pane-899-tickets` and not as a pane of its own.)
fn cards(size: (f32, f32)) -> Vec<Pane> {
    let mut all = panes(size);
    all.push(ticket(size));
    all
}

/// Reports' list, a card on its own.
fn reports(size: (f32, f32)) -> Pane {
    let rt = crate::ui::report::tests::list(&Arc::new(Fake::console()), size);
    Pane {
        name: "reports",
        rt,
        card: "main-card",
        rule: "main-rule",
    }
}

/// A report opened from Reports' list, the second card beside it.
fn report(size: (f32, f32)) -> Pane {
    let mut rt = crate::ui::report::tests::list(&Arc::new(Fake::console()), size);
    crate::ui::report::tests::open(&mut rt, "reports-week");
    Pane {
        name: "report",
        rt,
        card: "side-card",
        rule: "side-rule",
    }
}

/// Every card the render tests draw: [`cards`], Reports and an open report. The scroll tests use
/// [`cards`] alone (Reports' own scroll is tested in `report/tests.rs`, in windows of its own).
fn drawn(size: (f32, f32)) -> Vec<Pane> {
    let mut all = cards(size);
    all.push(reports(size));
    all.push(report(size));
    all
}

/// Every card, opened at 1200 by 800 and then drawn in a window of `size`.
fn panes_resized(size: (f32, f32)) -> Vec<Pane> {
    let mut all = cards(WIDE);
    for pane in &mut all {
        pane.rt.set_viewport(size, 2.0);
        frames(&mut pane.rt, 30);
    }
    all
}

/// The element keyed `key`, as the tools see it.
fn info(rt: &Runtime<State>, key: &str) -> rune::ElementInfo {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("no {key}"))
}

/// The texts drawn at `size` whose top lies in `[from, to)`.
fn titled(rt: &Runtime<State>, size: f32, from: f32, to: f32) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.rect[1] >= from && e.rect[1] < to)
        .filter(|e| e.text_style.as_ref().is_some_and(|s| s.size == size))
        .filter_map(|e| e.text)
        .collect()
}

/// The render of the whole screen, and how many device pixels make a point.
fn pixels(rt: &mut Runtime<State>) -> (u32, Vec<u8>, f32) {
    let screen = rect(rt, "kit-root");
    let (w, _, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    (w, rgba, w as f32 / screen[2])
}

type Rgb = [u8; 3];

fn at(px: &(u32, Vec<u8>, f32), x: f32, y: f32) -> Rgb {
    let (w, rgba, scale) = px;
    let i = (((y * scale) as u32 * w + (x * scale) as u32) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn differs(a: Rgb, b: Rgb) -> bool {
    a.iter()
        .zip(b)
        .map(|(a, b)| (*a as i32 - b as i32).abs())
        .sum::<i32>()
        > 12
}

/// How far along the diagonal from the card's corner `(x, y)`, leaning by `(dx, dy)` into the
/// card, the first pixel that is not the window's base is: 0 at a square corner, r(1 - 1/√2)
/// for a corner of radius r.
fn corner(px: &(u32, Vec<u8>, f32), x: f32, y: f32, dx: f32, dy: f32) -> f32 {
    let outside = at(px, x - 3.0 * dx, y - 3.0 * dy);
    let mut t = 0.0;
    while t < 12.0 {
        if differs(at(px, x + t * dx, y + t * dy), outside) {
            return t;
        }
        t += 0.125;
    }
    t
}

/// Asserts the card is drawn as a card: 14-point corners, a 1-point border, a header 52 tall
/// and a title at 17.
fn is_a_card(pane: &mut Pane, dark: bool) {
    let what = format!("{} in {}", pane.name, if dark { "dark" } else { "light" });
    let card = info(&pane.rt, pane.card);
    assert_eq!(card.radius, 14.0, "{what}: the card's corners");
    assert!(
        card.border_color.is_some(),
        "{what}: the card has no border"
    );
    let rule = info(&pane.rt, pane.rule);
    assert_eq!(
        rule.rect[1] - card.rect[1],
        HEAD,
        "{what}: the header's height ({:?} in {:?})",
        rule.rect,
        card.rect
    );
    let titles = titled(&pane.rt, 17.0, card.rect[1], rule.rect[1]);
    assert!(!titles.is_empty(), "{what}: no title at 17 in the header");

    let px = pixels(&mut pane.rt);
    let [x, y, w, h] = card.rect;
    // The border is a point thick: the run of border pixels below the top edge's middle.
    let outside = at(&px, x + w / 2.0, y - 3.0);
    let scale = px.2;
    let mut run = 0;
    while differs(at(&px, x + w / 2.0, y + run as f32 / scale), outside) && run < 8 {
        run += 1;
    }
    assert!(
        (run as f32 - scale).abs() <= 1.0,
        "{what}: the border is {run} device pixels thick at {scale} to a point"
    );
    // Each corner is rounded at 14: the diagonal meets the arc 4.1 points in, not at the corner
    // itself (square) nor 2.3 in (8).
    for (name, cx, cy, dx, dy) in [
        ("top left", x, y, 1.0, 1.0),
        ("top right", x + w - 1.0, y, -1.0, 1.0),
        ("bottom left", x, y + h - 1.0, 1.0, -1.0),
        ("bottom right", x + w - 1.0, y + h - 1.0, -1.0, -1.0),
    ] {
        let t = corner(&px, cx, cy, dx, dy);
        assert!(
            (3.0..=5.0).contains(&t),
            "{what}: the {name} corner meets the diagonal {t} points in, not 4.1 (radius 14)"
        );
    }
}

/// console-api.md, "A card": from 900 points each content pane is a card with a hairline
/// border, corners of 14 and a header 52 tall holding the title at 17, in light and dark.
#[test]
fn each_content_pane_is_a_card_with_its_header_light_and_dark() {
    for mut pane in drawn(WIDE) {
        for dark in [false, true] {
            pane.rt.set_system_dark(dark);
            frames(&mut pane.rt, 3);
            is_a_card(&mut pane, dark);
        }
    }
}

/// The channel's quiet line follows its title, and its controls end at the card's right.
#[test]
fn the_channels_header_holds_a_quiet_line_and_the_controls_at_the_right() {
    let mut pane = channel(WIDE);
    let card = info(&pane.rt, pane.card);
    let rule = info(&pane.rt, pane.rule);
    let counts = info(&pane.rt, "channel-counts");
    let title = titled(&pane.rt, 17.0, card.rect[1], rule.rect[1]);
    assert_eq!(title.len(), 1, "one title: {title:?}");
    assert!(
        counts.rect[1] >= card.rect[1] && counts.rect[1] < rule.rect[1],
        "the line is in the header"
    );
    assert!(
        counts.text_style.as_ref().is_some_and(|s| s.size < 17.0),
        "the line is quieter than the title"
    );
    let more = info(&pane.rt, "channel-more");
    let end = card.rect[0] + card.rect[2];
    assert!(
        more.rect[1] >= card.rect[1]
            && more.rect[1] < rule.rect[1]
            && end - (more.rect[0] + more.rect[2]) <= 20.0,
        "the controls at the right of the header: {:?} in {:?}",
        more.rect,
        card.rect
    );
    let _ = &mut pane;
}

/// The thread's bar: its quiet line, the place, and its controls at the right.
#[test]
fn the_threads_header_holds_the_place_and_its_controls_at_the_right() {
    let pane = thread(WIDE);
    let card = info(&pane.rt, pane.card);
    let rule = info(&pane.rt, pane.rule);
    let place = info(&pane.rt, "thread-place");
    assert!(place.rect[1] >= card.rect[1] && place.rect[1] < rule.rect[1]);
    let bar = rect(&pane.rt, "thread-bar");
    assert_eq!(bar[3], HEAD);
    let end = card.rect[0] + card.rect[2];
    let last = pane
        .rt
        .elements()
        .into_iter()
        .filter(|e| {
            !e.exiting
                && e.rect[1] >= bar[1]
                && e.rect[1] + e.rect[3] <= bar[1] + bar[3]
                && e.rect[2] > 0.0
        })
        .map(|e| e.rect[0] + e.rect[2])
        .fold(0.0f32, f32::max);
    assert!(
        end - last <= 20.0,
        "the controls reach the right of the header: {last} of {end}"
    );
}

/// The texts drawn at less than 17 whose top lies in the header of `pane`'s card.
fn quiet_in_header(pane: &Pane) -> Vec<String> {
    let card = info(&pane.rt, pane.card);
    let rule = info(&pane.rt, pane.rule);
    pane.rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting && e.rect[1] >= card.rect[1] && e.rect[1] < rule.rect[1])
        .filter(|e| {
            e.text_style
                .as_ref()
                .is_some_and(|s| s.size < 17.0 && s.size > 10.0)
        })
        .filter(|e| e.rect[0] >= card.rect[0] && e.rect[0] < card.rect[0] + card.rect[2])
        .filter_map(|e| e.text)
        .collect()
}

/// console-api.md, "A card": each header holds the title at 17 and one quiet line after it,
/// the line quieter than the title and in the header, at the title's right.
#[test]
fn each_header_holds_its_title_and_one_quiet_line_after_it() {
    for mut pane in drawn(WIDE) {
        for dark in [false, true] {
            pane.rt.set_system_dark(dark);
            frames(&mut pane.rt, 3);
            let card = info(&pane.rt, pane.card);
            let rule = info(&pane.rt, pane.rule);
            let titles: Vec<_> = pane
                .rt
                .elements()
                .into_iter()
                .filter(|e| !e.exiting && e.rect[1] >= card.rect[1] && e.rect[1] < rule.rect[1])
                .filter(|e| e.text_style.as_ref().is_some_and(|s| s.size == 17.0))
                .collect();
            assert!(!titles.is_empty(), "{} ({dark}): a title at 17", pane.name);
            let quiet: Vec<_> = pane
                .rt
                .elements()
                .into_iter()
                .filter(|e| !e.exiting && e.rect[1] >= card.rect[1] && e.rect[1] < rule.rect[1])
                .filter(|e| {
                    e.text_style
                        .as_ref()
                        .is_some_and(|s| s.size < 17.0 && s.size >= 11.0)
                        && e.text.as_ref().is_some_and(|t| t.chars().count() > 3)
                        && e.rect[0] >= titles[0].rect[0] + titles[0].rect[2] - 0.5
                        && e.rect[0] > titles[0].rect[0]
                })
                .collect();
            assert!(
                !quiet.is_empty(),
                "{} (dark {dark}): no quiet line after the title in {:?}",
                pane.name,
                quiet_in_header(&pane)
            );
            // System's quiet line is its state in a word, drawn in the header after "System".
            if pane.name == "system" {
                let word = info(&pane.rt, "system-word");
                assert!(
                    word.rect[0] >= titles[0].rect[0] + titles[0].rect[2] - 0.5
                        && word.rect[1] >= card.rect[1]
                        && word.rect[1] < rule.rect[1]
                        && word.text.as_deref().is_some_and(|w| !w.is_empty()),
                    "system: its state after the title: {word:?}"
                );
                assert!(
                    quiet.iter().any(|q| q.text == word.text),
                    "system: the state is the quiet line: {quiet:?}"
                );
            }
        }
    }
}

/// Puts the pane's own read back to Loading, or to Failed: what its screen shows until it lands.
fn unread(pane: &mut Pane, failed: bool) {
    use crate::ui::{channel, reports, system, thread, ticket, tickets};
    pane.rt.update(|st, _| match st.top_mut() {
        Screen::Channel(c) => {
            c.read = if failed {
                channel::Read::Failed
            } else {
                channel::Read::Loading
            }
        }
        Screen::Thread(t) => {
            t.read = if failed {
                thread::Read::Failed
            } else {
                thread::Read::Loading
            }
        }
        Screen::Tickets(t) => {
            t.read = if failed {
                tickets::Read::Failed
            } else {
                tickets::Read::Loading
            }
        }
        Screen::Ticket(t) => {
            t.read = if failed {
                ticket::Read::Failed
            } else {
                ticket::Read::Loading
            }
        }
        Screen::System(s) => {
            s.read = if failed {
                system::Read::Failed
            } else {
                system::Read::Loading
            }
        }
        Screen::Reports(r) => {
            r.read = if failed {
                reports::Read::Failed
            } else {
                reports::Read::Loading
            }
        }
        _ => panic!("no pane with a read on top"),
    });
    frames(&mut pane.rt, 3);
}

/// console-api.md, "A card": a header holds one quiet line at every moment, so while the read is
/// not in it says "Loading", or that it failed, after the title (channel, thread, Tickets, a
/// ticket, Reports and System).
#[test]
fn a_header_keeps_one_quiet_line_while_its_read_is_loading_or_has_failed() {
    let panes: [fn((f32, f32)) -> Pane; 6] = [channel, thread, tickets, ticket, reports, system];
    for make in panes {
        for (failed, words) in [(false, "Loading"), (true, "Could not read it")] {
            let mut pane = make(WIDE);
            unread(&mut pane, failed);
            let card = info(&pane.rt, pane.card);
            let lines: Vec<_> = pane
                .rt
                .elements()
                .into_iter()
                .filter(|e| !e.exiting && e.key.as_deref() == Some("header-wait"))
                .collect();
            assert_eq!(
                lines.len(),
                1,
                "{} (failed {failed}): one quiet line: {lines:?}",
                pane.name
            );
            let line = &lines[0];
            assert_eq!(
                line.text.as_deref(),
                Some(words),
                "{} (failed {failed})",
                pane.name
            );
            assert!(
                line.rect[1] >= card.rect[1] && line.rect[1] < card.rect[1] + HEAD,
                "{} (failed {failed}): the line is in the header: {:?} of {:?}",
                pane.name,
                line.rect,
                card.rect
            );
            let title = pane
                .rt
                .elements()
                .into_iter()
                .filter(|e| {
                    !e.exiting && e.rect[1] >= card.rect[1] && e.rect[1] < card.rect[1] + HEAD
                })
                .find(|e| e.text_style.as_ref().is_some_and(|s| s.size == 17.0))
                .unwrap_or_else(|| panic!("{}: a title at 17", pane.name));
            assert!(
                line.rect[0] >= title.rect[0] + title.rect[2] - 0.5,
                "{} (failed {failed}): the line follows the title: {:?} {:?}",
                pane.name,
                line.rect,
                title.rect
            );
        }
    }
}

/// A ticket's quiet line is its title; Tickets' and Settings' are their own words.
#[test]
fn the_ticket_tickets_and_settings_headers_say_what_they_hold() {
    let mut pane = ticket(WIDE);
    let words = quiet_in_header(&pane);
    let title = read(&mut pane.rt, |st| match st.top() {
        Screen::Ticket(t) => match &t.read {
            crate::ui::ticket::Read::Ready(d) => d.title.clone(),
            _ => panic!("the ticket is not read"),
        },
        _ => panic!("no ticket on top"),
    });
    assert!(
        words
            .iter()
            .any(|w| title.starts_with(w.trim_end_matches('…'))),
        "the ticket's header holds its title {title:?}: {words:?}"
    );
    let pane = tickets(WIDE);
    assert!(
        quiet_in_header(&pane)
            .iter()
            .any(|w| w.ends_with(" tickets")),
        "Tickets' line: {:?}",
        quiet_in_header(&pane)
    );
    let pane = settings(WIDE);
    assert!(
        quiet_in_header(&pane)
            .iter()
            .any(|w| w == "This device and the console"),
        "Settings' line: {:?}",
        quiet_in_header(&pane)
    );
}

fn opacity(rt: &Runtime<State>, key: &str) -> f32 {
    info(rt, key).opacity
}

/// Wheels the pane's card by `dy` (positive shows what is above) and lets the line follow.
fn scroll(pane: &mut Pane, dy: f32) {
    let [x, y, w, h] = info(&pane.rt, pane.card).rect;
    pane.rt.wheel(x + w / 2.0, y + h / 2.0, dy);
    frames(&mut pane.rt, 20);
}

/// console-api.md, "A card": the line under the header shows only while the content is
/// scrolled.
#[test]
fn the_headers_line_shows_only_while_the_content_is_scrolled() {
    for mut pane in panes_resized(SHORT) {
        scroll(&mut pane, 5000.0);
        assert_eq!(
            opacity(&pane.rt, pane.rule),
            0.0,
            "{}: no line at the top",
            pane.name
        );
        scroll(&mut pane, -60.0);
        assert_eq!(
            opacity(&pane.rt, pane.rule),
            1.0,
            "{}: the line while scrolled",
            pane.name
        );
        scroll(&mut pane, 5000.0);
        assert_eq!(
            opacity(&pane.rt, pane.rule),
            0.0,
            "{}: no line back at the top",
            pane.name
        );
    }
}

/// console-api.md, "Two cards": the second card is 560 wide at first, and at least 460.
#[test]
fn the_second_card_is_560_wide_at_first_and_no_narrower_than_460() {
    let mut pane = thread(WIDE);
    let main = rect(&pane.rt, "main-card");
    let side = rect(&pane.rt, "side-card");
    assert_eq!(side[2], 560.0);
    assert!(
        main[0] + main[2] < side[0],
        "the channel's card ends before the thread's"
    );
    // Dragged to the narrowest.
    let [x, y, w, h] = rect(&pane.rt, "thread-handle");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    pane.rt.pointer_down(x, y);
    pane.rt.frame(1.0 / 60.0);
    pane.rt.pointer_move(x + 300.0, y);
    pane.rt.frame(1.0 / 60.0);
    pane.rt.pointer_move(x + 600.0, y);
    pane.rt.frame(1.0 / 60.0);
    pane.rt.pointer_up(x + 600.0, y);
    frames(&mut pane.rt, 60);
    assert_eq!(rect(&pane.rt, "side-card")[2], 460.0);
}

/// Tickets beside a ticket: the ticket's card is 560 wide at first.
#[test]
fn a_ticket_is_a_second_card_560_wide_at_first() {
    let pane = ticket(WIDE);
    let (main, side) = (rect(&pane.rt, "main-card"), rect(&pane.rt, "side-card"));
    assert_eq!(side[2], 560.0, "{side:?}");
    assert!(
        main[0] + main[2] <= side[0] + 0.5,
        "the list's card ends before the ticket's: {main:?} {side:?}"
    );
    assert!(main[2] >= 320.0, "the list keeps its 320: {main:?}");
}

/// From 900 points a ticket's card is beside the list, never covering it (console-api.md,
/// Tickets "A press"), at least 460 wide: the list keeps 320 where the window allows it and
/// takes what is left where it does not.
#[test]
fn a_ticket_card_is_beside_the_list_from_900_and_no_narrower_than_460() {
    for width in [900.0, 1000.0, 1095.0, 1096.0, 1150.0, 1400.0] {
        let mut pane = ticket((width, 800.0));
        let (main, side) = (rect(&pane.rt, "main-card"), rect(&pane.rt, "side-card"));
        assert!(side[2] >= 460.0, "{width}: the ticket's card {side:?}");
        assert!(
            main[0] + main[2] <= side[0] + 0.5,
            "{width}: the list {main:?} beside the card {side:?}"
        );
        if width >= 1096.0 {
            assert!(main[2] >= 320.0, "{width}: the list {main:?}");
        }
        assert!(has(&pane.rt, "home"), "{width}: the left column stays");
        is_a_card(&mut pane, false);
    }
    let pane = ticket((1096.0, 800.0));
    assert_eq!(rect(&pane.rt, "side-card")[2], 460.0);
}

/// A ticket's page with its facts in a rail beside the text: the rail scrolls apart from the
/// text, and the header's line follows both.
#[test]
fn the_facts_rail_scrolling_shows_the_headers_line() {
    let mut pane = ticket((1400.0, 800.0));
    pane.rt.click("ticket-page");
    pane.rt.set_viewport((1400.0, 200.0), 2.0);
    frames(&mut pane.rt, 60);
    let pane = &mut Pane {
        card: "main-card",
        rule: "main-rule",
        ..pane
    };
    assert!(
        has(&pane.rt, "ticket-rail"),
        "the page is wide enough for its rail"
    );
    let wheel = |pane: &mut Pane, key: &str, dy: f32| {
        let [x, y, w, h] = info(&pane.rt, key).rect;
        pane.rt.wheel(x + w / 2.0, y + h / 2.0, dy);
        frames(&mut pane.rt, 20);
    };
    wheel(pane, "ticket-rail", 5000.0);
    assert_eq!(opacity(&pane.rt, pane.rule), 0.0, "no line at the top");
    wheel(pane, "ticket-rail", -60.0);
    assert_eq!(
        opacity(&pane.rt, pane.rule),
        1.0,
        "the line while the rail is scrolled"
    );
    // The text scrolled and back to its top does not hide the line while the rail is down.
    wheel(pane, "ticket-main", -60.0);
    wheel(pane, "ticket-main", 5000.0);
    assert_eq!(
        opacity(&pane.rt, pane.rule),
        1.0,
        "the rail is still scrolled"
    );
    wheel(pane, "ticket-rail", 5000.0);
    assert_eq!(
        opacity(&pane.rt, pane.rule),
        0.0,
        "no line with both at the top"
    );
}

/// A ticket page open with its facts in a rail, the rail scrolled and the line showing.
fn rail_scrolled() -> Pane {
    let mut pane = ticket((1400.0, 800.0));
    pane.rt.click("ticket-page");
    pane.rt.set_viewport((1400.0, 200.0), 2.0);
    frames(&mut pane.rt, 60);
    assert!(has(&pane.rt, "ticket-rail"), "the page has its rail");
    let [x, y, w, h] = info(&pane.rt, "ticket-rail").rect;
    pane.rt.wheel(x + w / 2.0, y + h / 2.0, -60.0);
    frames(&mut pane.rt, 20);
    let pane = Pane {
        card: "main-card",
        rule: "main-rule",
        ..pane
    };
    assert_eq!(opacity(&pane.rt, pane.rule), 1.0, "the rail is scrolled");
    pane
}

/// Back from the page to the Tickets list: the rail is not drawn, so its scroll goes with it
/// and the list, at its top, has no line.
#[test]
fn a_rail_that_goes_with_its_page_no_longer_holds_the_line() {
    let mut pane = rail_scrolled();
    pane.rt.click("back");
    until(&mut pane.rt, |st| matches!(st.top(), Screen::Tickets(_)));
    frames(&mut pane.rt, 30);
    assert!(!has(&pane.rt, "ticket-rail"), "the page is gone");
    assert_eq!(opacity(&pane.rt, pane.rule), 0.0, "no line at the top");
}

/// Another pane in the rail's place does not inherit its scroll.
#[test]
fn a_pane_that_replaces_a_scrolled_rail_starts_with_no_line() {
    let mut pane = rail_scrolled();
    pane.rt.update(|st, _| crate::ui::settings::open(st));
    until(
        &mut pane.rt,
        |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
    );
    frames(&mut pane.rt, 30);
    assert!(!has(&pane.rt, "ticket-rail"));
    assert_eq!(opacity(&pane.rt, pane.rule), 0.0, "no line at the top");
}

/// From 900 points a thread that cannot sit beside its channel (left 300 + 320 + 460 + the
/// cards' gaps is 1096) covers it as one card and the left column stays.
#[test]
fn between_900_and_the_beside_width_the_thread_card_covers_the_channel() {
    let mut pane = thread((1000.0, 800.0));
    let (main, side) = (rect(&pane.rt, "main-card"), rect(&pane.rt, "side-card"));
    assert_eq!(
        main[0], side[0],
        "one card over the other: {main:?} {side:?}"
    );
    assert!(
        !has(&pane.rt, "thread-handle"),
        "no handle to size a card that covers"
    );
    assert!(has(&pane.rt, "home"), "the left column stays");
    is_a_card(&mut pane, false);
}

/// Under 900 points and on the iPhone nothing changes: no pane is a card, no header is 52 and
/// no title is 17, and the header's line is always drawn.
#[test]
fn under_900_points_and_on_the_phone_no_pane_is_a_card() {
    for size in [(899.0, 800.0), PHONE] {
        for pane in panes(size) {
            for key in ["main-card", "side-card", "main-rule", "side-rule"] {
                assert!(!has(&pane.rt, key), "{} at {size:?} has {key}", pane.name);
            }
            let top = titled(&pane.rt, 17.0, 0.0, 60.0);
            assert!(
                top.is_empty(),
                "{} at {size:?}: a title at 17: {top:?}",
                pane.name
            );
        }
        let mut pane = thread(size);
        let bar = rect(&pane.rt, "thread-bar");
        assert_eq!(bar[3], 48.0, "the thread's bar at {size:?}");
        let _ = &mut pane;
    }
}

/// Under 900 points each pane is drawn as it was before cards: the kept drawings
/// `screens/pane-899-*.txt` were written by the code before t-1016 (the Tickets filter and every
/// other place and size included), and the phone's are the kept drawings of 390 points, which
/// this ticket leaves as they were.
#[test]
fn under_900_points_each_pane_is_drawn_as_it_was_before_cards() {
    for mut pane in panes((899.0, 800.0)) {
        let name = format!("pane-899-{}", pane.name);
        compare(&mut pane.rt, &name);
    }
}

/// A glyph box's most contrasting pixel against the card's background, in the box's own middle
/// rows: the ink a text is painted in, not its metadata.
fn ink(px: &(u32, Vec<u8>, f32), r: [f32; 4], bg: Rgb) -> i32 {
    let mut best = 0;
    let mut y = r[1];
    while y < r[1] + r[3] {
        let mut x = r[0];
        while x < r[0] + r[2] {
            let p = at(px, x, y);
            best = best.max(
                p.iter()
                    .zip(bg)
                    .map(|(a, b)| (*a as i32 - b as i32).abs())
                    .sum(),
            );
            x += 0.5;
        }
        y += 0.5;
    }
    best
}

/// t-1035: Inbox's title and its quiet line are painted, not just present, in light and dark,
/// on the card's own background, while the Inbox is the main pane and while Home's read is out.
#[test]
fn inbox_header_text_is_inked_in_light_and_dark() {
    for dark in [false, true] {
        let mut pane = inbox(WIDE);
        pane.rt.set_system_dark(dark);
        frames(&mut pane.rt, 3);
        let card = info(&pane.rt, pane.card);
        let px = pixels(&mut pane.rt);
        // The card's background, from a point of its header clear of any text.
        let bg = at(&px, card.rect[0] + card.rect[2] / 2.0, card.rect[1] + 4.0);
        for key in ["inbox-title", "inbox-counts"] {
            let r = info(&pane.rt, key).rect;
            assert!(ink(&px, r, bg) > 120, "{key} is painted (dark {dark})");
        }
    }
}

/// t-1050: the channel's card keeps its hairline on both sides the whole height, beside an open
/// thread as beside the post list, in light and dark, with the posts scrolled and not. Each of
/// the four cases gets a fresh pane, so no case starts where the last one left the posts.
#[test]
fn the_channel_card_keeps_its_side_borders_beside_an_open_thread() {
    let mut bad = vec![];
    for dark in [false, true] {
        for scrolled in [false, true] {
            let mut pane = thread(WIDE);
            pane.rt.set_system_dark(dark);
            frames(&mut pane.rt, 3);
            let card = rect(&pane.rt, "main-card");
            let before = rect(&pane.rt, "entry-75")[1];
            if scrolled {
                pane.rt
                    .wheel(card[0] + card[2] / 2.0, card[1] + card[3] / 2.0, 300.0);
                frames(&mut pane.rt, 20);
                assert_ne!(
                    rect(&pane.rt, "entry-75")[1],
                    before,
                    "the posts scrolled (dark {dark})"
                );
            } else {
                assert_eq!(rect(&pane.rt, "entry-75")[1], before);
            }
            let root = rect(&pane.rt, "kit-root");
            let (w, h, rgba) = pane
                .rt
                .capture_subtree_pixels("kit-root")
                .expect("renders")
                .to_rgba()
                .expect("pixels");
            let scale = w as f32 / root[2];
            let px = |x: u32, y: u32| {
                assert!(x < w && y < h);
                let i = ((y * w + x) * 4) as usize;
                [rgba[i], rgba[i + 1], rgba[i + 2]]
            };
            let dist = |a: [u8; 3], b: [u8; 3]| -> i32 {
                (0..3)
                    .map(|c| (i32::from(a[c]) - i32::from(b[c])).abs())
                    .sum()
            };
            // The hairline is `scale` pixels wide: every pixel column of it, on each side.
            let wide = scale.round().max(1.0) as u32;
            let left = (card[0] * scale).round() as u32;
            let right = ((card[0] + card[2]) * scale).round() as u32 - 1;
            let top = (card[1] * scale).round() as u32;
            let bottom = ((card[1] + card[3]) * scale).round() as u32;
            let radius = (14.0 * scale).ceil() as u32;
            let mid = top + radius + 4;
            for (name, edge_x, step) in [("left", left, 1i64), ("right", right, -1)] {
                let col = |k: u32, y: u32| px((edge_x as i64 + step * i64::from(k)) as u32, y);
                let edge = col(0, mid);
                let fill = col(wide + 3, mid);
                assert_ne!(edge, fill, "the border shows by the header (dark {dark})");
                // The straight part, below the top corner and above the bottom one, every row.
                for y in top + radius + 2..=bottom - radius - 2 {
                    for k in 0..wide {
                        if col(k, y) != edge {
                            bad.push((dark, scrolled, name, "straight", k, y));
                        }
                    }
                }
                // The rounded corners: each row has a pixel nearer the hairline's colour than
                // the card's fill, within a radius of the side.
                for y in (top..top + radius + 2).chain(bottom - radius - 1..bottom) {
                    let near = (0..radius + wide).any(|k| {
                        let c = col(k, y);
                        dist(c, edge) < dist(c, fill)
                    });
                    if !near {
                        bad.push((dark, scrolled, name, "corner", 0, y));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "the border is gone at {bad:?}");
}
