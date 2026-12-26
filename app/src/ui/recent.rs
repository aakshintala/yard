//! Recent: the owner's followed threads, in the server's latest-activity order.

use std::cell::Cell;
use std::rc::Rc;

use rune::{El, ScrollPos, ScrollSpec, col, el, row, text};
use rune_kit::{Button, Kit, Spinner};

use super::{Device, Screen, State, card, home, needs};
use crate::client::{
    nav::Nav,
    recent::{self, RecentError, Row},
};

pub struct Recent {
    uid: u64,
    origin: String,
    page: Option<recent::Recent>,
    pending: Option<recent::Recent>,
    nav: Option<Nav>,
    error: Option<RecentError>,
    busy: bool,
    pulling: bool,
    offset: Rc<Cell<f32>>,
    armed: bool,
    visible: bool,
}

fn find(st: &mut State, uid: u64) -> Option<&mut Recent> {
    st.screens.iter_mut().find_map(|(_, s)| match s {
        Screen::Recent(r) if r.uid == uid => Some(r),
        _ => None,
    })
}

pub fn open(st: &mut State) {
    let Some(origin) = st.kept() else { return };
    st.opened += 1;
    let uid = st.opened;
    let page = st.last.recent(&origin);
    let nav = home::nav_now(st).cloned();
    super::open_place(
        st,
        Screen::Recent(Recent {
            uid,
            origin,
            page,
            pending: None,
            nav,
            error: None,
            busy: false,
            pulling: false,
            offset: Rc::default(),
            armed: true,
            visible: true,
        }),
    );
    load(st, uid, None);
}

fn load(st: &mut State, uid: u64, before: Option<u64>) {
    let Some(r) = find(st, uid) else { return };
    if r.busy {
        return;
    }
    r.busy = true;
    let origin = r.origin.clone();
    let from = origin.clone();
    let started = super::run(
        st,
        move |f| {
            (
                recent::get(f, &from, before),
                crate::client::nav::get(f, &from).ok(),
            )
        },
        move |st, (answer, nav), _| land(st, uid, before, answer, nav),
    );
    if !started {
        land(
            st,
            uid,
            before,
            Err(RecentError::Read(crate::client::ReadError::NoAnswer)),
            None,
        );
    }
}

fn land(
    st: &mut State,
    uid: u64,
    before: Option<u64>,
    answer: Result<recent::Recent, RecentError>,
    nav: Option<Nav>,
) {
    let Some(r) = find(st, uid) else { return };
    r.busy = false;
    r.pulling = false;
    if nav.is_some() {
        r.nav = nav;
    }
    match answer {
        Ok(mut page) => {
            r.error = None;
            if let Some(old) = &r.page {
                if before.is_some() {
                    let mut joined = old.topics.clone();
                    for row in page.topics {
                        if !joined.iter().any(|x| x.thread.id == row.thread.id) {
                            joined.push(row);
                        }
                    }
                    page.topics = joined;
                } else if old.topics.len() > 30 {
                    let first_ids: Vec<_> = page.topics.iter().map(|x| x.thread.id).collect();
                    page.topics.extend(
                        old.topics
                            .iter()
                            .filter(|x| !first_ids.contains(&x.thread.id))
                            .cloned(),
                    );
                    page.next_before = old.next_before;
                }
            }
            if before.is_none() && r.offset.get() > 1.0 && r.page.is_some() {
                r.pending = Some(page);
                return;
            }
            r.pending = None;
            r.page = Some(page.clone());
            let origin = r.origin.clone();
            st.last.keep_recent(&origin, &page);
        }
        Err(error) => {
            if r.page.is_none() {
                r.error = Some(error);
            }
        }
    }
}

pub(super) fn tick(st: &mut State) -> bool {
    let uid = match super::layout::main_screen(st) {
        Screen::Recent(r) => r.uid,
        _ => return false,
    };
    load(st, uid, None);
    true
}

pub(super) fn pulled(st: &mut State) -> bool {
    let shown = match super::layout::main_screen(st) {
        Screen::Recent(r) => Some(r.uid),
        _ => None,
    };
    let open = st.nav.entries().to_vec();
    let mut returning = None;
    for (id, screen) in &mut st.screens {
        if open.contains(id)
            && let Screen::Recent(r) = screen
        {
            let visible = shown == Some(r.uid);
            if visible && !r.visible {
                returning = Some(r.uid);
            }
            r.visible = visible;
        }
    }
    if let Some(uid) = returning {
        load(st, uid, None);
    }
    let Some(uid) = shown else { return false };
    let Some(r) = find(st, uid) else { return false };
    let pull = super::pull::pulled(r.offset.get(), &mut r.armed);
    let pending = if r.offset.get() <= 1.0 {
        r.pending.take()
    } else {
        None
    };
    let changed = pending.is_some();
    if let Some(page) = pending {
        r.page = Some(page.clone());
        let origin = r.origin.clone();
        st.last.keep_recent(&origin, &page);
    }
    if pull {
        if let Some(r) = find(st, uid) {
            r.pulling = true;
        }
        load(st, uid, None);
    }
    pull || changed
}

/// Convert a Recent Direct message into the same target used by an Inbox row.
fn inbox_row(row: &Row) -> crate::client::inbox::Unread {
    let mut u = row.thread.clone();
    if u.direct_role.is_none()
        && u.place != "General"
        && !u.place.starts_with('#')
        && !u.place.is_empty()
    {
        u.direct_role = Some(u.place.clone());
        if row.replies > 0 {
            u.direct_thread = Some(crate::client::inbox::DirectThread {
                id: u.id,
                title: u.title.clone(),
            });
        }
    }
    u
}

pub(super) fn rows(r: &Recent) -> Vec<(u64, String)> {
    r.page
        .as_ref()
        .map(|p| {
            p.topics
                .iter()
                .map(|r| (r.thread.id, r.thread.title.clone()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn view(r: &Recent, k: &Kit, back: bool, device: &Device) -> El {
    let mut header = card::bar(device);
    if back {
        header = header.child(super::icons::back(k));
    }
    header = header.child(card::words(
        card::title("Recent", device, k).key("recent-title"),
        card::quiet("Latest activity first", device, k),
    ));
    let mut list = col().w_full().children(r.pulling.then(|| {
        row().w_full().justify_center().py(8.0).child(
            Spinner::new()
                .size(18.0)
                .color(k.c.text_muted)
                .build(k)
                .key("recent-pull-spinner"),
        )
    }));
    match &r.page {
        None => {
            let message = match r.error {
                None => "Loading",
                Some(RecentError::Unsupported) => "Update yard to see Recent.",
                Some(_) => "Recent could not be read.",
            };
            list = list.child(
                text(message)
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .px(16.0)
                    .py(12.0),
            );
            if matches!(r.error, Some(RecentError::Read(_))) {
                let uid = r.uid;
                list = list.child(
                    Button::new("Retry")
                        .on_press(move |st: &mut State| load(st, uid, None))
                        .build(k)
                        .key("recent-retry"),
                );
            }
        }
        Some(page) if page.topics.is_empty() => {
            list = list.child(
                text("No threads yet.")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .px(16.0)
                    .py(12.0),
            );
        }
        Some(page) => {
            if let Some(nav) = &r.nav {
                for (i, row) in page.topics.iter().enumerate() {
                    let u = inbox_row(row);
                    list = list.child(needs::latest_entry(
                        &u,
                        nav,
                        k,
                        row.unread,
                        row.owes.iter().any(|o| o == "owner"),
                        true,
                    ));
                    if i + 1 < page.topics.len() {
                        list = list.child(
                            el().pl(62.0)
                                .pr(16.0)
                                .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden()),
                        );
                    }
                }
            }
            if let Some(before) = page.next_before {
                let uid = r.uid;
                list = list.child(
                    Button::new("Show older")
                        .disabled(r.busy)
                        .on_press(move |st: &mut State| load(st, uid, Some(before)))
                        .build(k)
                        .key("recent-older"),
                );
            }
        }
    }
    let offset = Rc::clone(&r.offset);
    let list = col()
        .key("recent-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .always_bounce_y(true)
        .on_scroll_offset(move |at: ScrollPos| offset.set(at.offset[1]))
        .child(list);
    col()
        .key("recent-page")
        .w_full()
        .h_full()
        .child(header)
        .children(card::on(device).then(|| card::rule(device, k)))
        .child(card::follow(list, device))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, click, compare, has, home_settled, kept, rect, runtime, texts, until,
    };
    use std::sync::Arc;

    fn open_page(
        fake: &Arc<Fake>,
        size: (f32, f32),
        theme: rune::ColorScheme,
    ) -> rune::Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(move |st, _| {
            st.theme = theme;
            home::refresh(st);
        });
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        rt
    }

    #[test]
    fn the_list_preserves_order_and_distinguishes_read_rows_and_direct_targets() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(
            ids.iter().map(|r| r.0).collect::<Vec<_>>(),
            [14, 13, 12, 11]
        );
        assert!(has(&rt, "unread-14") && has(&rt, "unread-13"));
        assert!(!has(&rt, "recent-unread-14") && has(&rt, "recent-unread-13"));
        let page = match rt.state.top() {
            Screen::Recent(r) => r.page.as_ref().unwrap(),
            _ => unreachable!(),
        };
        let with_reply = inbox_row(&page.topics[2]);
        let without_reply = inbox_row(&page.topics[3]);
        assert_eq!(with_reply.direct_thread.unwrap().id, 12);
        assert!(without_reply.direct_thread.is_none());
        assert_eq!(without_reply.direct_role.as_deref(), Some("flywheel"));
        click(&mut rt, "unread-14");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 14),
        );
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "unread-14"), "read threads stay in Recent");
    }

    #[test]
    fn recent_draws_on_phone_and_mac_in_both_themes() {
        for (size, width, theme, mode) in [
            (PHONE, "phone", rune::ColorScheme::Light, "light"),
            (PHONE, "phone", rune::ColorScheme::Dark, "dark"),
            (MAC, "mac", rune::ColorScheme::Light, "light"),
            (MAC, "mac", rune::ColorScheme::Dark, "dark"),
            ((320.0, 568.0), "narrow", rune::ColorScheme::Light, "light"),
        ] {
            let fake = Arc::new(Fake::console());
            let mut rt = open_page(&fake, size, theme);
            if size.0 < super::super::WIDE {
                assert!(rect(&rt, "bar-inbox")[0] < rect(&rt, "bar-recent")[0]);
                assert!(rect(&rt, "bar-recent")[0] < rect(&rt, "bar-tickets")[0]);
            } else {
                assert!(rect(&rt, "needs-you")[1] < rect(&rt, "recent")[1]);
            }
            compare(&mut rt, &format!("recent-{width}-{mode}"));
        }
    }

    #[test]
    fn a_needs_you_row_has_its_tag_and_a_row_menu() {
        let fake = Arc::new(Fake::console());
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"][0]["owes"] = serde_json::json!(["owner"]);
        fake.serve("/api/recent", page.to_string());
        let mut rt = open_page(&fake, MAC, rune::ColorScheme::Light);
        assert!(has(&rt, "recent-needs-you-14"));
        let [x, y, w, h] = rect(&rt, "unread-14");
        rt.secondary_down(x + w / 2.0, y + h / 2.0);
        rt.secondary_up(x + w / 2.0, y + h / 2.0);
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "thread-move"));
    }

    #[test]
    fn both_direct_rows_open_their_home_and_back_returns_to_recent() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        click(&mut rt, "unread-12");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 12),
        );
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        click(&mut rt, "unread-11");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if matches!(&c.place, super::super::channel::Place::Role(r) if r == "flywheel")),
        );
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
        assert!(has(&rt, "unread-11"));
    }

    #[test]
    fn recent_polls_while_shown_and_keeps_the_last_list_on_reopening() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let before = fake
            .asked()
            .iter()
            .filter(|u| u.ends_with("/api/recent"))
            .count();
        rt.frame(11.0);
        until(&mut rt, |_| {
            fake.asked()
                .iter()
                .filter(|u| u.ends_with("/api/recent"))
                .count()
                > before
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        rt.update(|st, _| super::super::back(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Home(_)));
        fake.hold_reads("/api/recent");
        rt.update(|st, _| open(st));
        assert!(matches!(rt.state.top(), Screen::Recent(r) if r.page.is_some()));
        fake.release_reads();
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
    }

    #[test]
    fn empty_failure_retry_and_old_server_are_distinct() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/recent", r#"{"topics":[],"next_before":null}"#);
        let rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        assert!(texts(&rt).contains(&"No threads yet.".to_owned()));
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/recent", Some(500));
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        assert!(has(&rt, "recent-retry"));
        fake.fail_reads("/api/recent", None);
        click(&mut rt, "recent-retry");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        assert!(has(&rt, "unread-14"));
        let fake = Arc::new(Fake::console());
        fake.fail_reads("/api/recent", Some(404));
        let rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        assert!(texts(&rt).contains(&"Update yard to see Recent.".to_owned()));
        assert!(!has(&rt, "recent-retry"));
    }

    #[test]
    fn refresh_keeps_scrolled_rows_in_place_and_later_failure_keeps_the_list() {
        let fake = Arc::new(Fake::console());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["topics"].as_array_mut().unwrap().reverse();
        let page: recent::Recent = serde_json::from_value(page).unwrap();
        rt.update(move |st, _| {
            let Screen::Recent(r) = st.top_mut() else {
                unreachable!()
            };
            r.offset.set(100.0);
            let uid = r.uid;
            land(st, uid, None, Ok(page), None);
        });
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(ids[0].0, 14);
        rt.update(|st, _| {
            let Screen::Recent(r) = st.top_mut() else {
                unreachable!()
            };
            r.offset.set(0.0);
            pulled(st);
        });
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(ids[0].0, 11);
        fake.fail_reads("/api/recent", Some(500));
        rt.update(|st, _| {
            tick(st);
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(ids[0].0, 11);
    }

    #[test]
    fn show_older_appends_a_page_and_keeps_read_rows() {
        let fake = Arc::new(Fake::console());
        let mut page: serde_json::Value =
            serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
        page["next_before"] = 11.into();
        fake.serve("/api/recent", page.to_string());
        page["topics"].as_array_mut().unwrap().truncate(1);
        page["topics"][0]["id"] = 7.into();
        page["next_before"] = serde_json::Value::Null;
        fake.serve("/api/recent?before=11", page.to_string());
        let mut rt = open_page(&fake, PHONE, rune::ColorScheme::Light);
        let rect = rect(&rt, "recent-list");
        rt.wheel(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0, -2000.0);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        click(&mut rt, "recent-older");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Recent(r) if !r.busy),
        );
        let ids = match rt.state.top() {
            Screen::Recent(r) => rows(r),
            _ => unreachable!(),
        };
        assert_eq!(
            ids.iter().map(|r| r.0).collect::<Vec<_>>(),
            [14, 13, 12, 11, 7]
        );
        assert!(!has(&rt, "recent-older"));
    }
}
