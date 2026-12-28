//! Hidden channels, opened from Settings (console-api.md, "Settings"; D-584-1 Q2): the pieces of
//! work and streams left out of the sidebar, by latest post, each opening its channel as Home's
//! rows do. Hiding and "Show in sidebar" are t-304's.

use crate::ui::Fit as _;
use rune::{El, ScrollSpec, col, text};
use rune_kit::Kit;

use super::channel::{self, Place};
use super::settings::{head, note};
use super::{Device, Screen, State, home};
use crate::client::nav::{self, Nav, Work};
use crate::client::topics::Channel;

pub(crate) struct Hidden {
    read: Read,
}

enum Read {
    Loading,
    /// The hidden pieces of work and streams, by latest post.
    Ready(Vec<Work>),
    Failed,
}

/// The hidden ones of `nav`, by latest post.
fn hidden(nav: &Nav) -> Vec<Work> {
    let mut works: Vec<Work> = nav.works.iter().filter(|w| w.hidden).cloned().collect();
    works.sort_by_key(|w| std::cmp::Reverse(w.last_at));
    works
}

/// Opens the list. It starts from the nav Home has read; with none (Home's read is still out, or
/// failed) it reads the nav itself, and the screen fills when that lands.
pub(crate) fn open(st: &mut State) {
    let known = home::nav(st).map(hidden);
    let read = known.map_or(Read::Loading, Read::Ready);
    let loading = matches!(read, Read::Loading);
    super::push(st, Screen::Hidden(Hidden { read }));
    let Some(origin) = st.kept().filter(|_| loading) else {
        return;
    };
    super::run(
        st,
        move |f| nav::get(f, &origin).map(|n| hidden(&n)),
        |st, answer, _| {
            if let Some((_, Screen::Hidden(h))) = st
                .screens
                .iter_mut()
                .find(|(_, s)| matches!(s, Screen::Hidden(_)))
            {
                h.read = answer.map_or(Read::Failed, Read::Ready);
            }
        },
    );
}

pub(crate) fn view(h: &Hidden, k: &Kit, back: bool, device: &Device) -> El {
    let mut rows = col().w_full().pb(16.0);
    let works: &[Work] = match &h.read {
        Read::Loading => {
            rows = rows.child(note("Loading", k));
            &[]
        }
        Read::Failed => {
            rows = rows.child(note("Could not read it", k));
            &[]
        }
        Read::Ready(works) if works.is_empty() => {
            rows = rows.child(note("No hidden channels", k));
            &[]
        }
        Read::Ready(works) => works,
    };
    for w in works {
        let place = Place::Channel(Channel::Work(w.slug.clone()), w.name.clone());
        let sign = home::channel_sign();
        rows = rows.child(
            home::press_row(format!("hidden-{}", w.slug), w.name.clone(), move |st| {
                channel::open(st, place.clone())
            })
            .child(home::sign_column(sign, 22.0, k))
            .child(
                text(w.name.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .grow(1.0)
                    .min_w(0.0)
                    .fit(k),
            ),
        );
    }
    col()
        .key("hidden")
        .w_full()
        .h_full()
        .child(head("Hidden channels", back, k))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(super::settings::column(rows, k, device)),
        )
}

/// What the tests wait on: the list on top has its read.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    matches!(st.top(), Screen::Hidden(h) if !matches!(h.read, Read::Loading))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use serde_json::Value;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{KEPT, PHONE, has, home_settled, kept, read, runtime, texts, until};

    fn opened(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st));
        rt.frame(1.0 / 60.0);
        rt
    }

    #[test]
    fn hidden_channels_are_listed_by_latest_post_and_each_opens_its_channel() {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        for w in nav["works"].as_array_mut().unwrap() {
            let slug = w["slug"].as_str().unwrap();
            w["hidden"] = ["fiber-cutover", "flaky-tests", "identities"]
                .contains(&slug)
                .into();
        }
        fake.serve("/api/nav", nav.to_string());
        let rt = opened(&fake);
        let keys: Vec<_> = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .filter_map(|e| e.key.filter(|k| k.starts_with("hidden-")))
            .collect();
        assert_eq!(
            keys,
            [
                "hidden-identities",
                "hidden-flaky-tests",
                "hidden-fiber-cutover"
            ]
        );
        assert!(texts(&rt).contains(&"Hidden channels".to_owned()));
        // A stream and a piece of work each open their channel.
        for (slug, name) in [("flaky-tests", "Flaky tests"), ("identities", "Identities")] {
            let mut rt = opened(&fake);
            crate::ui_tests::tap(&mut rt, &format!("hidden-{slug}"));
            rt.frame(1.0 / 60.0);
            assert!(
                read(&mut rt, |st| matches!(
                    st.top(),
                    Screen::Channel(c) if c.place == Place::Channel(Channel::Work(slug.into()), name.into())
                )),
                "{slug}"
            );
        }
    }

    /// Settings opened before Home's read lands, or after it failed, reads the nav itself.
    #[test]
    fn opened_before_home_has_its_nav_it_fills_when_the_nav_lands() {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["works"][4]["hidden"] = true.into();
        fake.serve("/api/nav", nav.to_string());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| open(st));
        assert!(texts(&rt).contains(&"Loading".to_owned()));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Hidden(h) if matches!(h.read, Read::Ready(_))),
        );
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "hidden-flaky-tests"));
        assert!(!texts(&rt).contains(&"No hidden channels".to_owned()));
    }

    #[test]
    fn a_nav_that_cannot_be_read_is_not_an_empty_list() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/nav", "{");
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| open(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Hidden(h) if matches!(h.read, Read::Failed)),
        );
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        assert!(shown.contains(&"Could not read it".to_owned()));
        assert!(!shown.contains(&"No hidden channels".to_owned()));
    }

    #[test]
    fn with_none_hidden_it_says_so() {
        let fake = Arc::new(Fake::console());
        let rt = opened(&fake);
        assert!(texts(&rt).contains(&"No hidden channels".to_owned()));
    }
}
