//! Skills settings (app/platforms.md, Skills): the roles and shared-pipeline job types, each with
//! how many skills it uses, and the one read of the collection that every skills screen shows.

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::Kit;

use super::settings::{column, group, head, note};
use super::{Device, Screen, State};
use crate::client::skills::{self, Pack, Target};

pub(crate) struct SkillsSettings {
    read: Read,
}

enum Read {
    Loading,
    Ready(Pack),
    Failed,
}

/// Always read again on opening, so changes made elsewhere become visible.
pub(crate) fn open(st: &mut State) {
    super::push(
        st,
        Screen::SkillsSettings(SkillsSettings {
            read: Read::Loading,
        }),
    );
    load(st);
}

/// Reads the collection again for every open skills screen; nothing when none is open. Only the
/// newest read lands: one that began before a write would show what is no longer so.
pub(super) fn load(st: &mut State) {
    if !st
        .screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::SkillsSettings(_)))
    {
        return;
    }
    st.skills_read += 1;
    let this = st.skills_read;
    let started = st.kept().is_some_and(|origin| {
        let from = origin.clone();
        super::run(
            st,
            move |f| skills::get(f, &origin),
            move |st, answer, _| {
                if st.skills_read == this && st.kept().as_deref() == Some(&*from) {
                    land(st, answer.ok());
                }
            },
        )
    });
    if !started {
        land(st, None);
    }
}

/// What a read gave. A failed one leaves what an earlier one gave.
fn land(st: &mut State, pack: Option<Pack>) {
    for (_, screen) in &mut st.screens {
        match (screen, &pack) {
            (Screen::SkillsSettings(s), Some(pack)) => s.read = Read::Ready(pack.clone()),
            (Screen::SkillsSettings(s), None) if matches!(s.read, Read::Loading) => {
                s.read = Read::Failed;
            }
            (Screen::SkillSelections(s), Some(pack)) => s.refresh(pack),
            _ => {}
        }
    }
}

/// `n` with a comma between its thousands.
fn grouped(n: u64) -> String {
    let mut digits = n.to_string();
    let mut at = digits.len();
    while at > 3 {
        at -= 3;
        digits.insert(at, ',');
    }
    digits
}

/// How many skills `target` uses and what they add to each job.
pub(super) fn summary(pack: &Pack, target: &Target) -> String {
    let (count, tokens) = pack.summary(target);
    format!("{count} on · adds about {} tokens", grouped(tokens))
}

/// One role or job type. Its summary goes under its name where both do not fit in a line.
fn target_row(pack: &Pack, target: Target, k: &Kit) -> El {
    let detail = summary(pack, &target);
    let words = row()
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .flex_wrap()
        .gap(4.0)
        .center_y()
        .child(
            text(target.label.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .grow(1.0)
                .wrap(),
        )
        .child(
            text(detail.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    let pack = pack.clone();
    row()
        .key(format!("skills-target-{}", target.key))
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .role("button")
        .label(format!("{}, {detail}", target.label))
        .child(words)
        .child(super::icons::mark(
            &super::icons::OPENS,
            super::icons::GLYPH,
            k.c.text_faint,
        ))
        .on_press(move |st: &mut State| {
            super::skill_selections::open(st, pack.clone(), target.clone());
        })
}

pub(crate) fn view(screen: &SkillsSettings, k: &Kit, back: bool, device: &Device) -> El {
    let mut content = col().w_full().pb(16.0);
    match &screen.read {
        Read::Loading => content = content.child(note("Loading", k)),
        Read::Failed => content = content.child(note("Could not read skills", k)),
        Read::Ready(pack) if !pack.configured => {
            content = content.child(note("No skill collection is set up", k))
        }
        Read::Ready(pack) => {
            let mut current = None;
            let mut rows = Vec::new();
            for target in pack.targets() {
                let title = target.group.clone().unwrap_or_else(|| "Roles".into());
                if current.as_ref().is_some_and(|g| g != &title) {
                    content = content.child(group(
                        current.as_deref().unwrap(),
                        std::mem::take(&mut rows),
                        k,
                    ));
                }
                current = Some(title);
                rows.push(target_row(pack, target, k));
            }
            if let Some(title) = current {
                content = content.child(group(&title, rows, k));
            }
        }
    }
    col()
        .key("skills-settings")
        .w_full()
        .h_full()
        .child(head("Skills", back, k))
        .child(
            col()
                .w_full()
                .key("skills-settings-list")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(column(content, k, device)),
        )
}

#[cfg(test)]
pub(super) fn settled(st: &State) -> bool {
    matches!(st.top(), Screen::SkillsSettings(s) if !matches!(s.read, Read::Loading))
}

#[cfg(test)]
mod tests;
