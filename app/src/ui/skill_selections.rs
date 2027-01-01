//! The skills of one role or job type (app/platforms.md, Skills): each skill of the collection with
//! what it is for and whether it is off, used when useful, or always used. A change is sent at
//! once; until its answer lands the row shows the new value, and a refused one shows the old.

use std::collections::BTreeMap;

use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Kit, RadioGroup, RadioItem, SegmentedControl, SegmentedMetrics,
    TextInput,
};

use super::page_frame::column_width;
use super::settings::{self, column, group, head, note};
use super::{Device, Screen, State};
use crate::client::Fetch;
use crate::client::skills::{self, Pack, Selection, Target};

/// What a skill can be, as the console writes it and as the row says it.
const VALUES: [(&str, &str); 3] = [
    ("off", "Off"),
    ("useful", "When useful"),
    ("always", "Always"),
];

pub(crate) struct SkillSelections {
    pack: Pack,
    target: Target,
    query: TextEdit,
    /// The writes that are out, each skill with the value it is to have.
    saving: BTreeMap<String, String>,
    /// What the last write's answer said, and whether it was done.
    said: Option<(String, bool)>,
}

impl SkillSelections {
    /// Shows what a later read says of the same target.
    pub(super) fn refresh(&mut self, pack: &Pack) {
        self.pack = pack.clone();
        match pack
            .targets()
            .into_iter()
            .find(|t| t.key == self.target.key)
        {
            Some(target) => self.target = target,
            // The role or job type has gone, or the collection has.
            None => self.target.selected.clear(),
        }
    }

    /// The skills the search leaves, a change that is out shown as if it were done.
    fn entries(&self) -> Vec<Selection> {
        let mut entries = self.pack.selections(&self.target, &self.query.text);
        for entry in &mut entries {
            if let Some(value) = self.saving.get(&entry.name) {
                entry.value.clone_from(value);
            }
        }
        entries
    }

    fn answered(&mut self, skill: &str, value: &str, line: String, done: bool) {
        self.saving.remove(skill);
        if done {
            let mut pack = self.pack.clone();
            pack.select(&self.target.key, skill, value);
            self.refresh(&pack);
        }
        self.said = Some((line, done));
    }
}

pub(super) fn open(st: &mut State, pack: Pack, target: Target) {
    super::push(
        st,
        Screen::SkillSelections(SkillSelections {
            pack,
            target,
            query: TextEdit::default(),
            saving: BTreeMap::new(),
            said: None,
        }),
    );
}

/// Sends `skill`'s new `value`. The value it has already sends nothing, and a skill whose last
/// change is still out takes no other.
fn set(st: &mut State, skill: &str, value: &str) {
    let Screen::SkillSelections(s) = st.top_mut() else {
        return;
    };
    let has = s.target.selected.get(skill).map_or("off", String::as_str);
    if s.saving.contains_key(skill) || has == value {
        return;
    }
    s.saving.insert(skill.to_owned(), value.to_owned());
    s.said = None;
    let target = s.target.key.clone();
    let passkey = st.passkey.clone();
    let (name, to) = (skill.to_owned(), value.to_owned());
    let job = {
        let (name, to) = (name.clone(), to.clone());
        move |f: &dyn Fetch, o: &str| skills::set(f, &*passkey, o, &target, &name, &to)
    };
    settings::send(st, job, move |screen, answer| {
        if let Screen::SkillSelections(s) = screen {
            let done = answer.is_ok();
            let line = settings::said(answer, "From the next job");
            let line = if done {
                line
            } else {
                format!("{name}: {line}")
            };
            s.answered(&name, &to, line, done);
        }
    });
}

/// The values `entry` can be given, with the one it has: a skill that has left the collection can
/// only be turned off.
fn values(entry: &Selection) -> Vec<(&'static str, &'static str)> {
    VALUES
        .into_iter()
        .filter(|(value, _)| !entry.missing || *value == "off" || *value == entry.value)
        .collect()
}

/// `entry`'s control in `room` points: its parts in a line, or one over the other when a word
/// would be cut.
fn control(entry: &Selection, k: &Kit, room: f32) -> El {
    let values = values(entry);
    let selected = values.iter().position(|(value, _)| *value == entry.value);
    let name = &entry.name;
    let label = format!("Use {name}");
    let widest = values
        .iter()
        .map(|(_, label)| text_width(label, k))
        .fold(0.0, f32::max);
    let padding = SegmentedMetrics::kit(k).padding_x;
    if (widest + 2.0 * padding) * values.len() as f32 > room {
        let mut group = RadioGroup::new().label(&label).hide_label();
        for (i, (value, label)) in values.into_iter().enumerate() {
            let skill = name.clone();
            group = group.item(
                RadioItem::new(label, selected == Some(i))
                    .key(format!("skill-{name}-{value}"))
                    .label_with(move |font, ink| {
                        text(label).font(font).color(ink).wrap_anywhere().min_w(0.0)
                    })
                    .on_select_tx(move |st: &mut State, _| set(st, &skill, value)),
            );
        }
        return group.build(k).key(format!("skill-{name}-use")).w_full();
    }
    let labels: Vec<_> = values.iter().map(|(_, label)| *label).collect();
    let mut control = SegmentedControl::new(&labels, selected).label(&label).fit();
    for (i, (value, _)) in values.iter().enumerate() {
        control = control.segment_key(i, format!("skill-{name}-{value}"));
    }
    let skill = name.clone();
    control
        .on_pick(move |st: &mut State, i, _| {
            if let Some((value, _)) = values.get(i) {
                set(st, &skill, value);
            }
        })
        .build(k)
        .key(format!("skill-{name}-use"))
}

fn text_width(words: &str, k: &Kit) -> f32 {
    rune::text::measure(words, &[], k.ty.ui, None).0
}

fn skill_row(entry: &Selection, k: &Kit, room: f32) -> El {
    let mut name = row()
        .key(format!("skill-{}-name", entry.name))
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .min_h(32.0)
        .center_y()
        .child(
            text(entry.name.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap_anywhere()
                .min_w(0.0),
        );
    if entry.value == "off" && !entry.missing {
        let skill = entry.name.clone();
        name = name
            .role("button")
            .label(format!("Use {} when useful", entry.name))
            .on_press(move |st: &mut State| set(st, &skill, "useful"));
    }
    let mut top = row().w_full().gap(8.0).center_y().child(name);
    if !entry.missing {
        let skill = entry.name.clone();
        top = top.child(
            Button::new("Read")
                .variant(ButtonVariant::Ghost)
                .on_press(move |st: &mut State, _: &mut Tx| {
                    super::skill_text::open(st, skill.clone());
                })
                .build(k)
                .key(format!("skill-{}-read", entry.name))
                .label(format!("Read {}", entry.name)),
        );
    }
    col()
        .key(format!("skill-{}", entry.name))
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(6.0)
        .child(top)
        .child(
            text(entry.description.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        )
        .child(row().w_full().child(control(entry, k, room)))
}

pub(crate) fn view(s: &SkillSelections, k: &Kit, back: bool, device: &Device) -> El {
    // What the group's box and its rows leave a control.
    let room = column_width(k, device) - 34.0 - 32.0;
    let entries = s.entries();
    let search = TextInput::new(&s.query)
        .selection_color(crate::ui::theme::selection(k))
        .placeholder("Search skills")
        .label("Search skills")
        .width(None)
        .on_edit_opt(|st: &mut State| match st.top_mut() {
            Screen::SkillSelections(s) => Some(&mut s.query),
            _ => None,
        })
        .build(k)
        .key("skill-search");
    let mut content = col().w_full().pb(16.0);
    if !entries.is_empty() {
        let title = super::skills_settings::summary(&s.pack, &s.target);
        let rows = entries.iter().map(|e| skill_row(e, k, room)).collect();
        content = content.child(group(&title, rows, k));
    } else if s.query.text.is_empty() {
        content = content.child(note("No skills in the collection", k));
    } else {
        content = content.child(note("No skills match", k));
    }
    let title = match &s.target.group {
        Some(repos) => format!("{}, {repos}", s.target.label),
        None => s.target.label.clone(),
    };
    let mut out = col()
        .key("skill-selections")
        .w_full()
        .h_full()
        .child(head(&title, back, k))
        .child(column(
            col().w_full().px(16.0).py(4.0).child(search),
            k,
            device,
        ))
        .child(
            col()
                .key("skill-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(column(content, k, device)),
        );
    if let Some((line, done)) = &s.said {
        let mut line = note(line.clone(), k).w_full().key("skill-said");
        if !done {
            line = line.color(k.c.danger.fg);
        }
        out = out.child(column(line, k, device));
    }
    out
}

#[cfg(test)]
impl SkillSelections {
    pub(super) fn busy(&self) -> bool {
        !self.saving.is_empty()
    }

    /// The value the row of `skill` shows.
    pub(super) fn shown(&self, skill: &str) -> Option<String> {
        self.entries()
            .into_iter()
            .find(|e| e.name == skill)
            .map(|e| e.value)
    }
}
