//! What one skill says, read only (app/platforms.md, Skills), from
//! `GET /api/skills/{name}/text`. The name in a role's or job type's skills opens it.

use rune::{El, ScrollSpec, Tx, col, row};
use rune_kit::{Button, Kit};

use super::settings::{column, head, note};
use super::{Device, Screen, State, links};
use crate::client::skills;

pub(crate) struct SkillText {
    name: String,
    read: Read,
}

enum Read {
    Loading,
    Ready(String),
    Failed,
}

pub(super) fn open(st: &mut State, name: String) {
    super::push(
        st,
        Screen::SkillText(SkillText {
            name,
            read: Read::Loading,
        }),
    );
    load(st);
}

/// Reads the text for the screen drawn, which must be a skill's.
fn load(st: &mut State) {
    let id = *st.nav.top();
    let origin = st.kept();
    let Screen::SkillText(screen) = st.top_mut() else {
        return;
    };
    screen.read = Read::Loading;
    let name = screen.name.clone();
    let started = origin.is_some_and(|origin| {
        super::run(
            st,
            move |f| skills::text(f, &origin, &name),
            move |st, answer, _| {
                let known = links::Known::of(super::home::nav_now(st), None, None);
                if let Some((_, Screen::SkillText(s))) =
                    st.screens.iter_mut().find(|(i, _)| *i == id)
                {
                    s.read = match answer {
                        Ok(said) => Read::Ready(links::link(&said, &known)),
                        Err(_) => Read::Failed,
                    };
                }
            },
        )
    });
    if !started && let Screen::SkillText(s) = st.top_mut() {
        s.read = Read::Failed;
    }
}

pub(crate) fn view(s: &SkillText, k: &Kit, back: bool, device: &Device) -> El {
    let content = col().w_full().pb(16.0);
    let content = match &s.read {
        Read::Loading => content.child(note("Loading", k)),
        Read::Failed => content.child(note("Could not read it", k)).child(
            row().px(16.0).child(
                Button::new("Retry")
                    .on_press(load)
                    .build(k)
                    .key("skill-text-retry"),
            ),
        ),
        Read::Ready(shown) => {
            let drawn = super::tables::build(
                links::drawn(shown),
                shown,
                super::code::Doc::new(format!("skill-{}", s.name)),
                k,
            );
            content.child(
                col()
                    .key("skill-text-body")
                    .w_full()
                    .px(16.0)
                    .py(8.0)
                    .child(super::theme::select_tree(drawn, k)),
            )
        }
    };
    col()
        .key("skill-text")
        .w_full()
        .h_full()
        .on_escape(|st: &mut State, _: &mut Tx| super::back(st))
        .child(head(&s.name, back, k))
        .child(
            col()
                .key("skill-text-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(column(content, k, device)),
        )
}

#[cfg(test)]
pub(super) fn settled(st: &State) -> bool {
    matches!(st.top(), Screen::SkillText(s) if !matches!(s.read, Read::Loading))
}
