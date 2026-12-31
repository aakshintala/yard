//! A row of Settings opened (console-api.md Amendment (13)): Models and Limits and timeouts
//! (each operating setting, changed on its row or, for a list, in its editor), Files, the answers
//! recorded for the owner as confirm cards (`answers.rs`), and Backups. Each is drawn from the
//! reads Settings made, and drawn again when Settings reads again. A row's unsent change is kept
//! here, one row at a time, and goes with the screen.

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::Kit;
use std::collections::BTreeMap;

use super::answers::{self, Cards};
use super::setting::{self, Setting};
use super::settings::{self, note, size};
use super::{Device, Screen, State};
use crate::client::picture::WriteError;
use crate::client::settings::{self as client, Settings as Read};
use crate::client::system::{Backup, System};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Models,
    Limits,
    Files,
    Answers,
    Backups,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Models => "Models",
            Kind::Limits => "Limits and timeouts",
            Kind::Files => "Files",
            Kind::Answers => "Answers recorded for you",
            Kind::Backups => "Backups",
        }
    }
}

/// Whether the operating setting `key` is listed under `kind`: the models under Models, every
/// other under Limits and timeouts.
pub(crate) fn holds(kind: Kind, key: &str) -> bool {
    let model = key.starts_with("models.") || key.ends_with(".model");
    match kind {
        Kind::Models => model,
        Kind::Limits => !model,
        _ => false,
    }
}

pub(crate) struct Section {
    pub(crate) kind: Kind,
    read: Option<Read>,
    system: Option<System>,
    /// A read of Settings has landed: until then it says "Loading".
    loaded: bool,
    names: BTreeMap<String, String>,
    /// The confirm cards Answers draws.
    pub(crate) cards: Cards,
    /// The settings changed on their rows, by key.
    rows: BTreeMap<String, Setting>,
    /// The row opened.
    open: Option<String>,
    /// The row a change was refused on, as the open one holds an unsent change.
    blocked: Option<String>,
}

impl Section {
    /// What a read of Settings gave. Answers keeps the last system when a read fails, as System
    /// did: its cards stay drawn while a write that got no reply is still being checked.
    pub(super) fn refresh(&mut self, read: Option<Read>, system: Option<System>) {
        self.loaded = true;
        // A failed read does not take away a change that was not sent.
        if read.is_some() || !self.unsent() {
            self.read = read;
            self.sync();
        }
        if self.kind == Kind::Answers {
            self.cards.landed(system.as_ref());
            if system.is_none() && self.system.is_some() {
                return;
            }
        }
        self.system = system;
    }

    /// Holds a row for each setting read that a row takes, with what was not sent kept.
    fn sync(&mut self) {
        let Some(read) = &self.read else {
            self.rows.clear();
            self.open = None;
            return;
        };
        let mut before = std::mem::take(&mut self.rows);
        for op in rows(read, self.kind) {
            let Some(mut row) = before.remove(&op.key).or_else(|| Setting::on_row(op)) else {
                continue;
            };
            row.refresh(Some(read));
            self.rows.insert(op.key.clone(), row);
        }
        if self
            .open
            .as_ref()
            .is_some_and(|key| !self.rows.contains_key(key))
        {
            self.open = None;
        }
    }

    fn unsent(&self) -> bool {
        self.open
            .as_ref()
            .and_then(|key| self.rows.get(key))
            .is_some_and(Setting::unsent)
    }

    pub(super) fn row(&mut self, key: &str) -> Option<&mut Setting> {
        self.rows.get_mut(key)
    }

    /// Opens the row `key` to change it, unless another row holds an unsent change.
    pub(super) fn change(&mut self, key: &str) -> Option<&mut Setting> {
        if self.open.as_deref() != Some(key) {
            if self.unsent() {
                self.blocked = Some(key.to_owned());
                return None;
            }
            self.cancel();
        }
        self.blocked = None;
        let row = self.rows.get_mut(key)?;
        row.line = None;
        self.open = Some(key.to_owned());
        Some(row)
    }

    /// Text was typed in the row `key`: a row that may not change goes back.
    pub(super) fn typed(&mut self, key: &str) {
        if self.change(key).is_none()
            && let Some(row) = self.rows.get_mut(key)
        {
            row.cancel();
        }
    }

    /// Puts the open row's value back and closes it.
    pub(super) fn cancel(&mut self) {
        if let Some(row) = self.open.take().and_then(|key| self.rows.get_mut(&key)) {
            row.cancel();
        }
        self.blocked = None;
    }

    pub(super) fn answered(&mut self, answer: Result<String, WriteError>) {
        let Some(row) = self.open.as_ref().and_then(|key| self.rows.get_mut(key)) else {
            return;
        };
        if row.answered(answer) {
            self.open = None;
            self.blocked = None;
        }
    }

    /// The row whose menu is open, and the roles' names it shows.
    pub(super) fn menu(&self) -> Option<(&Setting, &BTreeMap<String, String>)> {
        let row = self.rows.get(self.open.as_ref()?)?;
        Some((row, &self.names))
    }

    #[cfg(test)]
    pub(super) fn held(&self, key: &str) -> Option<&Setting> {
        self.rows.get(key)
    }

    #[cfg(test)]
    pub(super) fn busy(&self) -> bool {
        self.cards.sending() || self.rows.values().any(|r| r.busy)
    }

    #[cfg(test)]
    pub(super) fn system(&self) -> Option<&System> {
        self.system.as_ref()
    }
}

pub(crate) fn open(st: &mut State, kind: Kind) {
    let (read, system) = settings::last(st);
    let loaded = st
        .screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Settings(p) if p.read.is_some()));
    let names = super::home::nav(st)
        .map(|nav| nav.display_names())
        .unwrap_or_default();
    let mut section = Section {
        kind,
        read,
        system,
        loaded,
        names,
        cards: Cards::default(),
        rows: BTreeMap::new(),
        open: None,
        blocked: None,
    };
    section.sync();
    super::push(st, Screen::Section(section));
}

fn title(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

pub(super) fn display(
    value: &serde_json::Value,
    input: Option<&client::Input>,
    names: &BTreeMap<String, String>,
) -> String {
    use client::Input;
    let model_choices = match input {
        Some(Input::Models { choices, .. } | Input::Model { choices }) => Some(choices),
        _ => None,
    };
    let one = |v: &serde_json::Value| -> String {
        match v {
            serde_json::Value::String(s) => {
                if let Some(choices) = model_choices {
                    choices
                        .iter()
                        .find(|c| c.name == *s)
                        .map(|c| c.display.clone())
                        .unwrap_or_else(|| s.clone())
                } else if matches!(input, Some(Input::Role { .. })) {
                    names.get(s).cloned().unwrap_or_else(|| s.clone())
                } else {
                    s.clone()
                }
            }
            serde_json::Value::Null => "None".into(),
            _ => v.to_string(),
        }
    };
    if let Some(items) = value.as_array() {
        return items
            .iter()
            .map(one)
            .collect::<Vec<_>>()
            .join(if model_choices.is_some() {
                ", then "
            } else {
                ", "
            });
    }
    match input {
        Some(Input::Bytes { .. }) => value.as_u64().map(size).unwrap_or_else(|| one(value)),
        Some(Input::Int { unit, .. }) if unit != "count" => format!("{} {unit}", one(value)),
        _ => one(value),
    }
}

/// A tier of a tiered step (`models.<step>.small`, `.normal`, `.deep`): the step and the tier.
fn tier(key: &str) -> Option<(&str, &str)> {
    let (step, tier) = key.rsplit_once('.')?;
    let step_is_models = step.starts_with("models.") && !step["models.".len()..].contains('.');
    (step_is_models && matches!(tier, "small" | "normal" | "deep")).then_some((step, tier))
}

/// The operating settings drawn as rows under `kind`. A tiered step has no row of its own: its
/// tiers are rows under its name.
pub(crate) fn rows(read: &Read, kind: Kind) -> impl Iterator<Item = &client::Operating> {
    let tiered: Vec<&str> = read
        .operating
        .iter()
        .filter_map(|o| tier(&o.key))
        .map(|(step, _)| step)
        .collect();
    read.operating
        .iter()
        .filter(move |o| holds(kind, &o.key) && !tiered.contains(&o.key.as_str()))
}

fn operating(s: &Section, read: &Read, k: &Kit) -> El {
    let mut groups: Vec<(String, Vec<(String, &client::Operating)>)> = Vec::new();
    for o in rows(read, s.kind) {
        let (group, label) = if s.kind == Kind::Limits {
            match o.key.rsplit_once('.') {
                Some((prefix, name)) => (prefix.to_owned(), name.to_owned()),
                None => ("Other".to_owned(), o.key.clone()),
            }
        } else if let Some((step, tier)) = tier(&o.key) {
            (title(step.trim_start_matches("models.")), title(tier))
        } else if let Some(role) = o
            .key
            .strip_prefix("roles.")
            .and_then(|s| s.strip_suffix(".model"))
        {
            (
                "Roles".to_owned(),
                s.names.get(role).cloned().unwrap_or_else(|| title(role)),
            )
        } else {
            (
                "Steps".to_owned(),
                title(o.key.strip_prefix("models.").unwrap_or(&o.key)),
            )
        };
        if let Some((_, items)) = groups.iter_mut().find(|(name, _)| *name == group) {
            items.push((label, o));
        } else {
            groups.push((group, vec![(label, o)]));
        }
    }
    if s.kind == Kind::Limits {
        groups.sort_by_key(|(name, _)| name == "Other");
    }
    // Whether the open row has been drawn, so a row refused a change knows where it is.
    let mut passed = false;
    let mut out = col().w_full();
    for (name, items) in groups {
        let items = items
            .into_iter()
            .map(|(label, o)| {
                let open = s.open.as_ref() == Some(&o.key);
                let item = match s.rows.get(&o.key) {
                    Some(held) => inline(s, o, held, label, passed, k),
                    None => opens(s, o, label, k),
                };
                passed |= open;
                item
            })
            .collect();
        out = out.child(settings::group(&name, items, k));
    }
    out
}

/// "Default <value>. Set by <who>: <why>", for a setting that is not at its default.
fn detail(s: &Section, o: &client::Operating, k: &Kit) -> Option<El> {
    if o.value == o.default && !o.is_set() {
        return None;
    }
    let mut detail = format!(
        "Default {}",
        display(&o.default, o.input.as_ref(), &s.names)
    );
    if let Some(by) = &o.set_by {
        detail.push_str(&format!(". Set by {}", s.names.get(by).unwrap_or(by)));
        if let Some(why) = &o.why {
            detail.push_str(&format!(": {why}"));
        }
    }
    Some(text(detail).font(k.ty.small).color(k.c.text_muted).wrap())
}

/// The row of a setting changed in an editor of its own.
fn opens(s: &Section, o: &client::Operating, label: String, k: &Kit) -> El {
    let held = o.clone();
    let mut content = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(text(label).font(k.ty.ui).color(k.c.text_base).wrap())
        .child(
            text(display(&o.value, o.input.as_ref(), &s.names))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    if let Some(line) = detail(s, o, k) {
        content = content.child(line);
    }
    row()
        .key(format!("setting-{}", o.key))
        .label(o.key.clone())
        .role("button")
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .child(content)
        .child(super::icons::mark(
            &super::icons::OPENS,
            super::icons::GLYPH,
            k.c.text_faint,
        ))
        .on_press(move |st: &mut State| {
            // Leaving the page drops what was not sent; a write in flight still lands.
            if let Screen::Section(s) = st.top_mut()
                && !s.rows.values().any(|r| r.busy)
            {
                s.cancel();
            }
            super::push(st, Screen::Setting(Setting::new(&held)))
        })
}

/// The row of a setting changed where it is: its name, which opens it, and its control, under it
/// when it does not fit beside. Opened, it draws what a change needs.
fn inline(
    s: &Section,
    o: &client::Operating,
    held: &Setting,
    label: String,
    passed: bool,
    k: &Kit,
) -> El {
    let key = o.key.clone();
    let mut name = col()
        .key(format!("setting-{}", o.key))
        .label(o.key.clone())
        .role("button")
        .grow(1.0)
        .min_w(140.0)
        .min_h(super::icons::TARGET)
        .gap(4.0)
        .justify_center()
        .child(text(label).font(k.ty.ui).color(k.c.text_base).wrap())
        .on_press(move |st: &mut State| {
            if let Screen::Section(s) = st.top_mut() {
                s.change(&key);
            }
        });
    if let Some(line) = detail(s, o, k) {
        name = name.child(line);
    }
    let control = col().w(232.0).child(setting::control(held, &s.names, k));
    let top = row()
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .center_y()
        .child(name)
        .child(control);
    let mut out = col().w_full().px(16.0).py(10.0).gap(8.0).child(top);
    if s.blocked.as_ref() == Some(&o.key) {
        let words = format!(
            "Set or cancel the change {} first",
            if passed { "above" } else { "below" }
        );
        out = out.child(
            text(words)
                .font(k.ty.ui)
                .color(k.c.danger.fg)
                .wrap()
                .key(format!("setting-blocked-{}", o.key)),
        );
    }
    if s.open.as_ref() == Some(&o.key) {
        for part in setting::draft(held, k) {
            out = out.child(part);
        }
    }
    if let Some(line) = &held.line {
        out = out.child(
            text(line.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key(held.id("setting-line")),
        );
    }
    out
}

fn files(read: &Read, k: &Kit) -> El {
    let list = |key: &str| match read.kept(key) {
        Some(serde_json::Value::Array(v)) => v
            .iter()
            .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_owned))
            .collect::<Vec<_>>()
            .join(", "),
        _ => "none".to_owned(),
    };
    let limit = read
        .kept("console.files_max_total_bytes")
        .and_then(serde_json::Value::as_u64)
        .map_or("no limit read".to_owned(), size);
    col()
        .w_full()
        .child(
            note(
                format!("{} of {limit} used", size(read.files.used_bytes)),
                k,
            )
            .key("files-used"),
        )
        .child(note(format!("Kinds: {}", list("console.file_kinds")), k))
        .child(note(
            format!("Scripts run on: {}", list("console.file_script_hosts")),
            k,
        ))
        .child(note("Changed in the config file", k))
}

/// The nightly push's line on the Backups screen, and whether it is drawn as bad
/// (console-api.md, Settings, The record).
pub(super) fn nightly(b: &Backup) -> (String, bool) {
    match (b.nightly_ok, b.nightly_at) {
        (Some(false), Some(at)) => (
            format!("Nightly push failed, last worked {}", super::when(at)),
            true,
        ),
        (Some(false), None) => ("Nightly push failed, none has worked".to_owned(), true),
        (Some(true), Some(at)) => (format!("Nightly push {}", super::when(at)), false),
        _ => ("No nightly push yet".to_owned(), false),
    }
}

fn backups(system: &System, k: &Kit) -> El {
    let Some(b) = &system.backup else {
        return note("None yet", k);
    };
    let last = b.last_at.map_or("No copy yet".to_owned(), |at| {
        format!("Last copy {}", super::when(at))
    });
    let (words, bad) = nightly(b);
    let mut push = note(words, k).key("backups-nightly");
    if bad {
        push = push.color(k.c.danger.fg);
    }
    col()
        .w_full()
        .child(note(last, k))
        .child(push)
        .child(note(format!("Copies go to {}", b.target), k))
}

pub(crate) fn view(s: &Section, k: &Kit, back: bool, device: &Device) -> El {
    let body = match (s.kind, &s.read, &s.system) {
        (Kind::Models | Kind::Limits, Some(read), _) => operating(s, read, k),
        (Kind::Files, Some(read), _) => files(read, k),
        (Kind::Answers, _, Some(system)) => answers::list(&s.cards, system, k),
        (Kind::Backups, _, Some(system)) => backups(system, k),
        _ if !s.loaded => note("Loading", k),
        _ => note("Could not read it", k),
    };
    let list = col().w_full().pt(8.0).pb(16.0).child(body);
    col()
        .key("section")
        .w_full()
        .h_full()
        .child(settings::head(s.kind.title(), back, k))
        .child(
            col()
                .w_full()
                .key("section-list")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(super::settings::column(list, k, device)),
        )
}

#[cfg(test)]
mod nightly_tests {
    use super::*;
    use crate::ui::when;

    fn backup(nightly_at: Option<i64>, nightly_ok: Option<bool>) -> Backup {
        Backup {
            last_at: Some(1_796_220_000_000),
            target: "second disk".into(),
            nightly_at,
            nightly_ok,
        }
    }

    const AT: i64 = 1_796_180_400_000;

    #[test]
    fn a_push_that_worked_reads_its_time() {
        assert_eq!(
            nightly(&backup(Some(AT), Some(true))),
            (format!("Nightly push {}", when(AT)), false)
        );
    }

    #[test]
    fn a_failed_push_after_one_worked_is_bad_and_reads_when_one_last_worked() {
        assert_eq!(
            nightly(&backup(Some(AT), Some(false))),
            (
                format!("Nightly push failed, last worked {}", when(AT)),
                true
            )
        );
    }

    #[test]
    fn a_failed_push_with_none_ever_worked_is_bad() {
        assert_eq!(
            nightly(&backup(None, Some(false))),
            ("Nightly push failed, none has worked".into(), true)
        );
    }

    #[test]
    fn no_push_yet_reads_so() {
        assert_eq!(
            nightly(&backup(None, None)),
            ("No nightly push yet".into(), false)
        );
    }
}
