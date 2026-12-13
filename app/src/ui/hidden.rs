//! Hidden channels, opened from Settings (console-api.md, "Settings"; D-584-1 Q2): the pieces of
//! work and streams left out of the sidebar, by latest post, each opening its channel as Home's
//! rows do. Hiding and "Show in sidebar" are t-304's.

use rune::{El, ScrollSpec, col, text};
use rune_kit::Kit;

use super::channel::{self, Place};
use super::settings::{head, note};
use super::{Device, Screen, State, home};
use crate::client::nav::Work;
use crate::client::topics::Channel;

pub struct Hidden {
    works: Vec<Work>,
}

/// Opens the list, from the nav Home last read.
pub fn open(st: &mut State) {
    let mut works: Vec<Work> = home::nav(st)
        .map(|n| n.works.iter().filter(|w| w.hidden).cloned().collect())
        .unwrap_or_default();
    works.sort_by_key(|w| std::cmp::Reverse(w.last_at));
    super::push(st, Screen::Hidden(Hidden { works }));
}

pub fn view(h: &Hidden, k: &Kit, back: bool, _device: &Device) -> El {
    let mut rows = col().w_full().pb(16.0);
    if h.works.is_empty() {
        rows = rows.child(note("No hidden channels", k));
    }
    for w in &h.works {
        let place = Place::Channel(Channel::Work(w.slug.clone()), w.name.clone());
        let sign = if w.kind == "work" { "◇" } else { "≈" };
        rows = rows.child(
            home::press_row(format!("hidden-{}", w.slug), w.name.clone(), move |st| {
                channel::open(st, place.clone())
            })
            .child(
                text(sign)
                    .font(k.ty.ui)
                    .color(k.c.text_faint)
                    .w(22.0)
                    .a11y_hidden(),
            )
            .child(
                text(w.name.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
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
                .child(rows),
        )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use serde_json::Value;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{KEPT, PHONE, home_settled, kept, read, runtime, texts, until};

    fn hidden(fake: &Arc<Fake>) -> Runtime<State> {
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
        let mut rt = hidden(&fake);
        let keys: Vec<_> = rt
            .elements()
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
        rt.click("hidden-flaky-tests");
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| matches!(
            st.top(),
            Screen::Channel(c) if c.place == Place::Channel(Channel::Work("flaky-tests".into()), "Flaky tests".into())
        )));
    }

    #[test]
    fn with_none_hidden_it_says_so() {
        let fake = Arc::new(Fake::console());
        let rt = hidden(&fake);
        assert!(texts(&rt).contains(&"No hidden channels".to_owned()));
    }
}
