//! The bottom bar under 900 points (console-api.md, Screens, "The phone, under 900px", "The bar"):
//! Home, Inbox, Recent, Tickets and Search, each an icon over its label and at least 44 points tall, in a
//! panel with fully rounded ends set 12 points in from the sides, with a soft shadow. It is drawn
//! under every screen the stack shows but the address field. The current tab has a tinted pill
//! behind it, and Home carries the health dot while yard is paused, stalled or down. Settings is the gear
//! at the top right of home, New thread the round "+" on home, and System a row in home's "Yard"
//! list. Every floating control is drawn as [`panel`].

use std::cell::Cell;

use rune::{El, Icon, col, el, icon, row, text};

use super::icons::{CLOCK, HOME, INBOX, SEARCH, TICKETS};
use rune_kit::Kit;

use super::{Screen, State, home};

/// A tab is at least this tall.
const TAB: f32 = 44.0;

/// The room the bar takes at the foot of the screen: a tab, the panel's padding and the gap
/// above and below it. The screen's content keeps this much clear.
pub(crate) const CLEAR: f32 = TAB + 8.0 + 4.0 + 10.0;

/// Reserve room for labels that wrap at large text sizes in a five-tab bar.
pub(super) fn clear(k: &Kit, width: f32) -> f32 {
    let available = ((width - 32.0) / 5.0).max(1.0);
    let size = super::text_size::held(k.ty.small, k).size;
    let label_width = 7.0 * size * 0.65;
    let lines = (label_width / available).ceil().max(1.0);
    let tab_height = (ICON + lines * size * 1.4).max(TAB);
    (tab_height + 8.0 + 4.0 + 10.0).max(CLEAR)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Home,
    Inbox,
    Recent,
    Tickets,
    Search,
}

thread_local! {
    /// The device asks for reduced transparency. Set as each frame is drawn.
    static SOLID: Cell<bool> = const { Cell::new(false) };
}

/// Sets whether floating panels draw a solid fill: the device asks for reduced transparency.
pub(super) fn set_solid(solid: bool) {
    SOLID.with(|s| s.set(solid));
}

/// A floating control's panel (console-api.md, "The phone, under 900px", "Floating controls"):
/// the page's colour at 80% over the content behind it blurred by 20 points, a soft shadow and a
/// hairline edge. When the device asks for reduced transparency the fill is solid and nothing
/// blurs. Its radius is the caller's.
pub(super) fn panel(e: El, k: &Kit) -> El {
    let e = e
        .border(1.0, k.c.border_muted)
        .shadow(4.0, 16.0, k.c.text_base.alpha(0.15));
    match SOLID.with(Cell::get) {
        true => e.fill(k.c.bg_base),
        false => e.fill(k.c.bg_base.alpha(0.8)).backdrop_blur(16.0),
    }
}

/// The tab the screen drawn belongs to: Search, Inbox, Recent, Tickets, else Home.
fn current(st: &State) -> Tab {
    match st.top() {
        Screen::Search(_) => Tab::Search,
        Screen::Needs(_) => Tab::Inbox,
        Screen::Recent(_) => Tab::Recent,
        Screen::Tickets(_) => Tab::Tickets,
        _ => Tab::Home,
    }
}

/// A tab's icon is this many points square, over its 10 point label (phone mock, INVENTORY.md 4).
const ICON: f32 = 22.0;

/// The current tab's icons (INVENTORY.md 4): the same paths as the outlines with their bodies
/// filled, the magnifier's handle still a stroke.
static HOME_ON: Icon = Icon::svg(
    "tab-home-on",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path fill="currentColor" d="M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6h-6v6H4a1 1 0 0 1-1-1Z"/></svg>"#,
);
static INBOX_ON: Icon = Icon::svg(
    "tab-inbox-on",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path fill="currentColor" d="M5.5 5h13L21 13v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-6Z"/></svg>"#,
);
static RECENT_ON: Icon = Icon::svg(
    "tab-recent-on",
    r#"<svg viewBox="0 0 24 24" fill="currentColor"><circle cx="12" cy="12" r="9"/></svg>"#,
);
static RECENT_CUT: Icon = Icon::svg(
    "tab-recent-cut",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M12 7v5l3 2"/></svg>"#,
);
static TICKETS_ON: Icon = Icon::svg(
    "tab-tickets-on",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><rect fill="currentColor" x="4" y="3" width="16" height="18" rx="2"/></svg>"#,
);
static SEARCH_ON: Icon = Icon::svg(
    "tab-search-on",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="11" cy="11" r="7" fill="currentColor"/><path d="m20 20-4-4"/></svg>"#,
);

/// The inner lines a filled icon cuts out, drawn over it in the pill's colour: the inbox's tray,
/// kept inside the body so the outline's outer edge stays whole, and the ticket's lines. The
/// house's door is a notch in its own path, and the magnifier has none.
static INBOX_CUT: Icon = Icon::svg(
    "tab-inbox-cut",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><clipPath id="b"><path d="M5.5 5h13L21 13v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-6Z"/></clipPath><path clip-path="url(#b)" d="M3 13h5l1.5 3h5L16 13h5"/></svg>"#,
);
static TICKETS_CUT: Icon = Icon::svg(
    "tab-tickets-cut",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M8 8h8M8 12h8M8 16h5"/></svg>"#,
);

/// A tab's two forms: its outline, and the filled form the current tab draws with the lines it
/// cuts out.
struct Forms {
    outline: &'static Icon,
    filled: &'static Icon,
    cut: Option<&'static Icon>,
}

const HOME_FORMS: Forms = Forms {
    outline: &HOME,
    filled: &HOME_ON,
    cut: None,
};
const INBOX_FORMS: Forms = Forms {
    outline: &INBOX,
    filled: &INBOX_ON,
    cut: Some(&INBOX_CUT),
};
const RECENT_FORMS: Forms = Forms {
    outline: &CLOCK,
    filled: &RECENT_ON,
    cut: Some(&RECENT_CUT),
};
const TICKETS_FORMS: Forms = Forms {
    outline: &TICKETS,
    filled: &TICKETS_ON,
    cut: Some(&TICKETS_CUT),
};
const SEARCH_FORMS: Forms = Forms {
    outline: &SEARCH,
    filled: &SEARCH_ON,
    cut: None,
};

/// The current tab's pill as drawn: its tint over the bar.
fn pill(k: &Kit) -> rune::Color {
    rune_kit::over(k.c.bg_accent.alpha(PILL), k.c.bg_base)
}

/// How strongly the current tab's pill is tinted with the accent.
const PILL: f32 = 0.18;

/// The colour of a tab's icon and label: the current tab's is the accent (the mock's owner
/// colour), the others' the muted text.
fn ink(now: bool, k: &Kit) -> rune::Color {
    if now { k.c.text_accent } else { k.c.text_muted }
}

/// A tab: `icon` over `shown`, named `label` for a screen reader.
fn tab(
    key: &str,
    icon: El,
    shown: &str,
    label: String,
    now: bool,
    open: fn(&mut State),
    k: &Kit,
) -> El {
    let mut tab = col()
        .key(key.to_owned())
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .min_h(TAB)
        .items_center()
        .justify_center()
        .radius(TAB / 2.0)
        .role("button")
        .label(label)
        .on_press(open)
        .child(icon)
        .child(
            text(shown.to_owned())
                .font(super::text_size::held(k.ty.small, k))
                .color(ink(now, k))
                .max_w_full()
                .wrap_anywhere(),
        );
    if now {
        tab = tab.fill(k.c.bg_accent.alpha(PILL));
    }
    tab
}

/// A tab's icon, `ICON` points square, keyed `<tab>-icon`: its outline, or on the current tab
/// its filled form with its inner lines drawn over it in the pill's colour.
fn glyph(key: &str, forms: &Forms, now: bool, k: &Kit) -> El {
    if !now {
        return icon(forms.outline, ICON)
            .key(format!("{key}-icon"))
            .color(ink(now, k))
            .a11y_hidden();
    }
    let mut on = el()
        .key(format!("{key}-icon"))
        .w(ICON)
        .h(ICON)
        .a11y_hidden()
        .child(icon(forms.filled, ICON).color(ink(now, k)));
    if let Some(cut) = forms.cut {
        on = on.child(
            icon(cut, ICON)
                .color(pill(k))
                .pin(Some(0.0), Some(0.0), None, None),
        );
    }
    on
}

/// Home's icon, with the health dot at its top right while yard is paused, stalled or down.
fn home_icon(health: Option<home::Health>, now: bool, k: &Kit) -> El {
    let icon = glyph("bar-home", &HOME_FORMS, now, k);
    let Some(h) = health else {
        return icon;
    };
    let colour = h.colour(k);
    el().child(icon).child(
        el().key("bar-home-dot")
            .w(8.0)
            .h(8.0)
            .radius(4.0)
            .fill(colour)
            .a11y_hidden()
            .pin(None, Some(0.0), Some(-6.0), None),
    )
}

/// Inbox's icon, with the Needs you count at its top right while anything needs the owner
/// (console-api.md, Inbox, "Its count"): unread threads add no number.
fn inbox_icon(count: u32, now: bool, k: &Kit) -> El {
    let icon = glyph("bar-inbox", &INBOX_FORMS, now, k);
    if count == 0 {
        return icon;
    }
    el().child(icon).child(
        el().key("bar-inbox-count")
            .min_w(16.0)
            .h(16.0)
            .px(4.0)
            .radius(8.0)
            .fill(k.c.warning.bg)
            .center()
            .a11y_hidden()
            .child(
                text(count.to_string())
                    .font(k.ty.small_medium)
                    .color(k.c.warning.fg),
            )
            .pin(None, Some(-6.0), Some(-16.0), None),
    )
}

fn go_home(st: &mut State) {
    home::cancel_inbox(st);
    home::go_home(st);
}

/// Leaves what is open for the place a tab names. An open thread closes, kept for the place it
/// was beside (`places`).
pub(super) fn leave(st: &mut State, open: fn(&mut State)) {
    super::places::stash(st);
    home::cancel_inbox(st);
    drop(st.nav.pop_to_root());
    st.prune();
    open(st);
}

/// Search keeps the place it is opened from (its In chip), so it does not leave the stack first.
fn open_search(st: &mut State) {
    home::cancel_inbox(st);
    super::search::open(st);
}

/// Inbox opens the Inbox screen from Home's read; Tickets opens its list.
fn open_inbox(st: &mut State) {
    leave(st, home::open_needs);
}

fn open_recent(st: &mut State) {
    leave(st, super::recent::open);
}

fn open_tickets(st: &mut State) {
    leave(st, super::tickets::open);
}

/// The bar for the screen drawn, `None` where it does not belong: the address field.
pub(crate) fn view(st: &State, k: &Kit) -> Option<El> {
    if matches!(st.top(), Screen::Field(_)) {
        return None;
    }
    let now = current(st);
    let health = home::health(st);
    let needs = home::nav_now(st).map_or(0, |n| n.needs_you);
    let inbox_label = match needs {
        0 => "Inbox".to_owned(),
        n => format!("Inbox, {n} {} you", if n == 1 { "needs" } else { "need" }),
    };
    let home_label = match health {
        Some(h) => format!("Home, {}", h.word()),
        None => "Home".to_owned(),
    };
    Some(
        col()
            .key("home-bar")
            .w_full()
            .px(12.0)
            .pt(4.0)
            .pb(10.0)
            .child(
                panel(
                    row()
                        .key("bar-panel")
                        .w_full()
                        .px(4.0)
                        .py(4.0)
                        .radius((TAB + 8.0) / 2.0),
                    k,
                )
                .child(tab(
                    "bar-home",
                    home_icon(health, now == Tab::Home, k),
                    "Home",
                    home_label,
                    now == Tab::Home,
                    go_home,
                    k,
                ))
                .child(tab(
                    "bar-inbox",
                    inbox_icon(needs, now == Tab::Inbox, k),
                    "Inbox",
                    inbox_label,
                    now == Tab::Inbox,
                    open_inbox,
                    k,
                ))
                .child(tab(
                    "bar-recent",
                    glyph("bar-recent", &RECENT_FORMS, now == Tab::Recent, k),
                    "Recent",
                    "Recent".into(),
                    now == Tab::Recent,
                    open_recent,
                    k,
                ))
                .child(tab(
                    "bar-tickets",
                    glyph("bar-tickets", &TICKETS_FORMS, now == Tab::Tickets, k),
                    "Tickets",
                    "Tickets".into(),
                    now == Tab::Tickets,
                    open_tickets,
                    k,
                ))
                .child(tab(
                    "bar-search",
                    glyph("bar-search", &SEARCH_FORMS, now == Tab::Search, k),
                    "Search",
                    "Search".into(),
                    now == Tab::Search,
                    open_search,
                    k,
                )),
            ),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;

    use super::super::{Screen, State, home};
    use crate::fixtures::Fake;
    use crate::ui_tests::{KEPT, PHONE, click, has, kept, rect, runtime, texts, until};

    fn home(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, crate::ui_tests::home_settled);
        rt
    }

    /// The buttons in the bar, left to right, by their names.
    fn tabs(rt: &Runtime<State>) -> Vec<(String, [f32; 4])> {
        let all = crate::ui_tests::on_screen(rt);
        let bar = all
            .iter()
            .find(|e| e.key.as_deref() == Some("home-bar"))
            .expect("the bar")
            .path
            .clone();
        let mut tabs: Vec<_> = all
            .into_iter()
            .filter(|e| !e.exiting && e.role == "button" && e.path.starts_with(&bar))
            .map(|e| (e.label.unwrap_or_default(), e.rect))
            .collect();
        tabs.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
        tabs
    }

    #[test]
    fn the_bar_holds_home_inbox_recent_tickets_and_search() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        let check = |rt: &Runtime<State>, screen: &str| {
            let tabs = tabs(rt);
            let names: Vec<&str> = tabs.iter().map(|(n, _)| n.as_str()).collect();
            // Inbox's name carries its count (`inbox_carries_the_needs_you_count`).
            assert_eq!(
                names,
                ["Home", "Inbox, 4 need you", "Recent", "Tickets", "Search"],
                "{screen}"
            );
            for (name, r) in &tabs {
                assert!(r[3] >= 44.0, "{screen}: {name} is {r:?}");
            }
        };
        check(&rt, "home");
        // Settings, System and New thread are home's own controls, not tabs.
        assert!(has(&rt, "home-settings") && has(&rt, "home-system") && has(&rt, "home-new"));
        for gone in ["bar-settings", "bar-system", "bar-new"] {
            assert!(!has(&rt, gone), "{gone}");
        }
        click(&mut rt, "channel-general");
        check(&rt, "a channel");
        assert!(!has(&rt, "home-new"), "the + is on home only");
        click(&mut rt, "bar-home");
        // System is in the "Yard" list at the foot of home's lists.
        let list = rect(&rt, "home-list");
        rt.wheel(list[0] + list[2] / 2.0, list[1] + list[3] / 2.0, -2000.0);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        click(&mut rt, "home-system");
        assert!(matches!(rt.state.top(), Screen::System(_)));
        check(&rt, "System");
        click(&mut rt, "bar-search");
        check(&rt, "search");
    }

    #[test]
    fn inbox_carries_the_needs_you_count() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        assert!(has(&rt, "bar-inbox-count"));
        // The count sits beside the icon, not over it.
        let (icon, count) = (rect(&rt, "bar-inbox-icon"), rect(&rt, "bar-inbox-count"));
        assert!(count[0] >= icon[0] + icon[2] - 0.5, "{icon:?} {count:?}");
        // The tab opens Inbox, titled with its two counts, the first the tab's own, and stays the current tab.
        click(&mut rt, "bar-inbox");
        assert!(matches!(rt.state.top(), Screen::Needs(_)));
        let shown = texts(&rt);
        assert!(shown.contains(&"Inbox".to_owned()));
        assert!(
            shown
                .iter()
                .any(|t| t.starts_with("4 need you, ") && t.ends_with(" unread")),
            "{shown:?}"
        );
        assert!(shown.contains(&"Needs you".to_owned()) && shown.contains(&"Unread".to_owned()));
        assert!(has(&rt, "bar-inbox-count"));
    }

    #[test]
    fn the_bar_is_hidden_while_the_keyboard_is_up_for_search_or_any_box() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        click(&mut rt, "bar-search");
        assert!(matches!(rt.state.top(), Screen::Search(_)) && has(&rt, "home-bar"));
        // The keyboard comes up for Search's field: the bar goes, not floating over the results.
        rt.set_keyboard_inset(300.0);
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "home-bar"));
        rt.set_keyboard_inset(0.0);
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "home-bar"));
    }

    #[test]
    fn the_tabs_draw_icons_not_text_glyphs() {
        let fake = Arc::new(Fake::console());
        let rt = home(&fake);
        // Home's lists mark a work channel with ◇ of their own; only the bar's texts count here.
        let all = crate::ui_tests::on_screen(&rt);
        let bar = all
            .iter()
            .find(|e| e.key.as_deref() == Some("home-bar"))
            .expect("the bar")
            .path
            .clone();
        let shown: Vec<String> = all
            .into_iter()
            .filter(|e| !e.exiting && e.path.starts_with(&bar))
            .filter_map(|e| e.text)
            .collect();
        // The 4 is Inbox's count, drawn as a number beside its icon.
        assert_eq!(shown, ["Home", "4", "Inbox", "Recent", "Tickets", "Search"]);
        for g in ["⌂", "✉", "◇", "⌕"] {
            assert!(!shown.contains(&g.to_owned()), "{g} is drawn as text");
        }
    }

    #[test]
    fn each_tab_icon_is_22_points_square_above_its_label() {
        let fake = Arc::new(Fake::console());
        let rt = home(&fake);
        for tab in [
            "bar-home",
            "bar-inbox",
            "bar-recent",
            "bar-tickets",
            "bar-search",
        ] {
            let icon = rect(&rt, &format!("{tab}-icon"));
            assert_eq!((icon[2], icon[3]), (22.0, 22.0), "{tab}: {icon:?}");
            let button = rect(&rt, tab);
            assert!(
                icon[1] >= button[1] && icon[1] + icon[3] <= button[1] + button[3],
                "{tab}: the icon is inside its button: {icon:?} {button:?}"
            );
        }
    }

    /// What each tab's icon draws, from the pixels: how many stroke pixels it has, which of its
    /// cells hold one (a shape), and its ink as the kept drawings write it.
    fn drawn(rt: &mut Runtime<State>, key: &str) -> (usize, Vec<bool>, String) {
        let screen = rect(rt, "kit-root");
        let (w, h, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .expect("renders with no window")
            .to_rgba()
            .expect("has pixels");
        let scale = w as f32 / screen[2];
        let r = rect(rt, key);
        let (x0, y0) = ((r[0] * scale).round() as u32, (r[1] * scale).round() as u32);
        let side = (r[2] * scale).round() as u32;
        let at = |x: u32, y: u32| {
            let i = (((y0 + y) * w + x0 + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2]]
        };
        let bg = at(0, 0);
        let on = |x: u32, y: u32| {
            let c = at(x, y);
            (0..3)
                .map(|i| (c[i] as i32 - bg[i] as i32).abs())
                .sum::<i32>()
                > 120
        };
        let mut cells = vec![];
        for gy in 0..11 {
            for gx in 0..11 {
                let (cx, cy) = (gx * side / 11, gy * side / 11);
                let (ex, ey) = (
                    ((gx + 1) * side / 11).min(side),
                    ((gy + 1) * side / 11).min(side),
                );
                cells.push((cy..ey).any(|y| (cx..ex).any(|x| on(x, y))));
            }
        }
        let count = (0..side)
            .flat_map(|y| (0..side).map(move |x| (x, y)))
            .filter(|&(x, y)| on(x, y))
            .count();
        let _ = h;
        (
            count,
            cells,
            crate::ui_tests::colours(w, h, &rgba, scale, r),
        )
    }

    #[test]
    fn each_tab_icon_draws_its_own_stroked_shape_in_its_tab_colour() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        let keys = [
            "bar-home-icon",
            "bar-inbox-icon",
            "bar-recent-icon",
            "bar-tickets-icon",
            "bar-search-icon",
        ];
        let all: Vec<_> = keys.iter().map(|k| drawn(&mut rt, k)).collect();
        for (i, (k, (count, cells, _))) in keys.iter().zip(&all).enumerate() {
            // Home is the current tab, drawn filled (`the_current_tab_draws_its_icon_filled`);
            // the others are outlines drawn at 22 points, not an empty or a filled square.
            if i > 0 {
                assert!((100..=1200).contains(count), "{k}: {count} stroke pixels");
            }
            assert!(cells.iter().filter(|c| **c).count() >= 12, "{k}: a shape");
        }
        for i in 0..keys.len() {
            for j in i + 1..keys.len() {
                assert_ne!(
                    all[i].1, all[j].1,
                    "{} and {} draw one shape",
                    keys[i], keys[j]
                );
            }
        }
        // Home is the current tab: its icon is the accent, the others' the muted text, and each
        // draws in the colour of its own label.
        let ink = |s: &str| s.split("ink=").nth(1).unwrap().to_owned();
        let inks: Vec<String> = all.iter().map(|a| ink(&a.2)).collect();
        assert_ne!(
            inks[0], inks[1],
            "the current tab's icon is not the muted ink"
        );
        assert_eq!(inks[1], inks[2]);
        assert_eq!(inks[1], inks[3]);
        assert_eq!(inks[1], inks[4]);
        let title = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("home-title"))
            .expect("title")
            .rect;
        let (_, _, base) = {
            let screen = rect(&rt, "kit-root");
            let (w, h, rgba) = rt
                .capture_subtree_pixels("kit-root")
                .unwrap()
                .to_rgba()
                .unwrap();
            (
                0,
                0,
                crate::ui_tests::colours(w, h, &rgba, w as f32 / screen[2], title),
            )
        };
        assert_ne!(
            inks[0],
            ink(&base),
            "the current tab's icon is the accent, not the body text"
        );
    }

    /// Whether the icon `key` draws ink at `at`, in the icon's 24 units, against its top-left
    /// corner (the tab's background).
    fn inked(rt: &mut Runtime<State>, key: &str, at: [f32; 2]) -> bool {
        let screen = rect(rt, "kit-root");
        let (w, _, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .expect("renders with no window")
            .to_rgba()
            .expect("has pixels");
        let scale = w as f32 / screen[2];
        let r = rect(rt, key);
        let px = |x: f32, y: f32| {
            let (x, y) = ((x * scale).round() as u32, (y * scale).round() as u32);
            let i = ((y * w + x) * 4) as usize;
            [rgba[i] as i32, rgba[i + 1] as i32, rgba[i + 2] as i32]
        };
        let bg = px(r[0], r[1]);
        let c = px(r[0] + at[0] / 24.0 * r[2], r[1] + at[1] / 24.0 * r[3]);
        (0..3).map(|i| (c[i] - bg[i]).abs()).sum::<i32>() > 120
    }

    /// Whether the icon `key` shows the pill's own colour at `at` (24 units), not the bar's base:
    /// the icon's corner is on the pill, and a point of the bar clear of the pill is the base.
    fn pill_coloured(rt: &mut Runtime<State>, key: &str, at: [f32; 2]) -> bool {
        let screen = rect(rt, "kit-root");
        let (w, _, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .expect("renders with no window")
            .to_rgba()
            .expect("has pixels");
        let scale = w as f32 / screen[2];
        let px = |x: f32, y: f32| {
            let (x, y) = ((x * scale).round() as u32, (y * scale).round() as u32);
            let i = ((y * w + x) * 4) as usize;
            [rgba[i] as i32, rgba[i + 1] as i32, rgba[i + 2] as i32]
        };
        let dist = |a: [i32; 3], b: [i32; 3]| (0..3).map(|i| (a[i] - b[i]).abs()).sum::<i32>();
        let r = rect(rt, key);
        let bar = rect(rt, "home-bar");
        let pill = px(r[0], r[1]);
        let base = px(bar[0] + 2.0, bar[1] + 2.0);
        let c = px(r[0] + at[0] / 24.0 * r[2], r[1] + at[1] / 24.0 * r[3]);
        dist(pill, base) > 6 && dist(c, pill) <= 6
    }

    /// Clicks `key` and lets the screen it opens finish coming in.
    fn settle(rt: &mut Runtime<State>, key: &str) {
        click(rt, key);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn the_current_tab_draws_its_icon_filled() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        // A point inside each icon's body, which its outline leaves empty.
        let tabs = [
            ("bar-home", [7.0, 13.0]),
            ("bar-inbox", [12.0, 9.0]),
            ("bar-recent", [8.0, 12.0]),
            ("bar-tickets", [12.0, 10.0]),
            ("bar-search", [11.0, 11.0]),
        ];
        for (t, _) in tabs {
            settle(&mut rt, t);
            let colours = |rt: &mut Runtime<State>, key: &str| {
                let c = drawn(rt, &format!("{key}-icon")).2;
                c.split("ink=").nth(1).unwrap().to_owned()
            };
            let on = colours(&mut rt, t);
            for (other, inside) in tabs {
                let key = format!("{other}-icon");
                if other == t {
                    assert!(inked(&mut rt, &key, inside), "{t}: its icon is filled");
                    let (count, _, _) = drawn(&mut rt, &key);
                    assert!(count < 1800, "{t}: a shape, not a filled square: {count}");
                } else {
                    assert!(!inked(&mut rt, &key, inside), "{t}: {other} is an outline");
                    assert_ne!(on, colours(&mut rt, other), "{t}: drawn in the accent");
                }
            }
        }
        // The body is filled; the inner lines are cut out in the pill's colour.
        settle(&mut rt, "bar-home");
        assert!(
            inked(&mut rt, "bar-home-icon", [7.0, 13.0]),
            "the house's body"
        );
        assert!(!inked(&mut rt, "bar-home-icon", [12.0, 19.5]), "the door");
        settle(&mut rt, "bar-inbox");
        assert!(
            inked(&mut rt, "bar-inbox-icon", [12.0, 9.0]),
            "the inbox's body"
        );
        assert!(!inked(&mut rt, "bar-inbox-icon", [12.0, 16.0]), "the tray");
        assert!(
            pill_coloured(&mut rt, "bar-inbox-icon", [12.0, 16.0]),
            "the tray is cut in the pill's colour"
        );
        assert!(
            inked(&mut rt, "bar-inbox-icon", [12.0, 18.5]),
            "under the tray"
        );
        assert!(
            inked(&mut rt, "bar-inbox-icon", [3.0, 13.0]),
            "the side stays whole"
        );
        settle(&mut rt, "bar-tickets");
        assert!(
            inked(&mut rt, "bar-tickets-icon", [12.0, 10.0]),
            "between lines"
        );
        for y in [8.0, 12.0, 16.0] {
            assert!(
                !inked(&mut rt, "bar-tickets-icon", [10.0, y]),
                "the line at {y}"
            );
            assert!(
                pill_coloured(&mut rt, "bar-tickets-icon", [10.0, y]),
                "the line at {y} is cut in the pill's colour"
            );
        }
        settle(&mut rt, "bar-search");
        assert!(inked(&mut rt, "bar-search-icon", [11.0, 11.0]), "the lens");
        assert!(
            inked(&mut rt, "bar-search-icon", [18.0, 18.0]),
            "the handle"
        );
        assert!(
            !inked(&mut rt, "bar-search-icon", [20.0, 16.0]),
            "beside the handle"
        );
    }

    #[test]
    fn new_thread_is_a_round_52_point_plus_above_the_bar_at_the_right() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        let plus = rect(&rt, "home-new");
        let bar = rect(&rt, "home-bar");
        assert_eq!((plus[2], plus[3]), (52.0, 52.0));
        assert!(
            plus[1] + plus[3] <= bar[1] + 0.5,
            "above the bar: {plus:?} {bar:?}"
        );
        assert!(plus[0] > PHONE.0 / 2.0, "at the right: {plus:?}");
        click(&mut rt, "home-new");
        assert!(rt.state.new_thread, "it opens the menu of places");
        assert!(!matches!(rt.state.top(), Screen::Stub(_)));
    }

    #[test]
    fn the_floating_panels_are_translucent_and_blurred_and_solid_with_reduced_transparency() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        let panels = ["bar-panel", "home-new"];
        let of = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.path.ends_with(key))
                .unwrap_or_else(|| panic!("{key} is drawn"))
        };
        for key in panels {
            let e = of(&rt, key);
            assert_eq!(e.backdrop_blur, 16.0, "{key} blurs what is behind it");
            assert!(
                (e.fill.a - 0.8).abs() < 0.01,
                "{key}'s fill is 80%: {:?}",
                e.fill
            );
        }
        rt.set_system_reduced_transparency(true);
        rt.frame(1.0 / 60.0);
        for key in panels {
            let e = of(&rt, key);
            assert_eq!(e.backdrop_blur, 0.0, "{key} does not blur");
            assert!(
                (e.fill.a - 1.0).abs() < 0.01,
                "{key}'s fill is solid: {:?}",
                e.fill
            );
        }
    }

    #[test]
    fn home_carries_the_health_dot_while_yard_is_paused_or_down() {
        let fake = Arc::new(Fake::console());
        let rt = home(&fake);
        assert!(!has(&rt, "bar-home-dot"), "running: no dot");

        let paused =
            crate::fixtures::nav::NAV.replace(r#""state": "running""#, r#""state": "paused""#);
        fake.serve("/api/nav", paused);
        let rt = home(&fake);
        assert!(has(&rt, "bar-home-dot"));
        assert_eq!(tabs(&rt)[0].0, "Home, paused");
        assert!(
            texts(&rt).contains(&"paused".to_owned()),
            "the System row's word"
        );

        let rt = home(&Arc::new(Fake::silent()));
        assert!(has(&rt, "bar-home-dot"));
        assert_eq!(tabs(&rt)[0].0, "Home, down");
    }

    #[test]
    fn down_shows_while_the_first_read_fails_with_system_still_reachable() {
        let mut rt = home(&Arc::new(Fake::silent()));
        assert!(has(&rt, "home-error"), "the error view");
        assert!(has(&rt, "home-system"), "the System row");
        assert_eq!(tabs(&rt)[0].0, "Home, down");
        click(&mut rt, "home-system");
        assert!(matches!(rt.state.top(), Screen::System(_)));
    }

    #[test]
    fn down_shows_when_a_refresh_gets_no_answer_after_a_read_that_landed() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake);
        assert!(!has(&rt, "bar-home-dot"));
        fake.fall_silent();
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| home::health(st).is_some());
        assert_eq!(tabs(&rt)[0].0, "Home, down");
        assert!(has(&rt, "bar-home-dot"));
        assert!(has(&rt, "home-system"));
        // The lists stay; the dot goes when a read lands again.
        fake.come_back();
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| home::health(st).is_none());
        assert_eq!(tabs(&rt)[0].0, "Home");
    }

    #[test]
    fn a_retry_after_a_failed_first_read_keeps_down_until_it_lands() {
        let fake = Arc::new(Fake::silent());
        let mut rt = home(&fake);
        assert_eq!(tabs(&rt)[0].0, "Home, down");
        fake.hold_reads("/api/nav");
        click(&mut rt, "try-again");
        assert!(
            matches!(rt.state.top(), Screen::Home(h) if matches!(h.read, super::super::home::Read::Loading))
        );
        assert_eq!(tabs(&rt)[0].0, "Home, down", "while the retry is out");
        fake.release_reads();
    }
}
