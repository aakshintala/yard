//! A row of Settings opened (console-api.md Amendment (13)): Models and Limits and timeouts
//! (each operating setting, opening its editor), Files, Roles, the answers recorded for the
//! owner with "Not what I said", and Backups. Each is drawn from the reads Settings made, and
//! drawn again when Settings reads again.

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::setting::Setting;
use super::settings::{self, line, note, size};
use super::{Device, Screen, State, home};
use crate::client::settings::{self as client, Settings as Read};
use crate::client::system::{Backup, System};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Models,
    Limits,
    Files,
    Roles,
    Answers,
    Backups,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Models => "Models",
            Kind::Limits => "Limits and timeouts",
            Kind::Files => "Files",
            Kind::Roles => "Roles",
            Kind::Answers => "Answers recorded for you",
            Kind::Backups => "Backups",
        }
    }
}

/// Whether the operating setting `key` is listed under `kind`: the models under Models, every
/// other under Limits and timeouts.
pub fn holds(kind: Kind, key: &str) -> bool {
    let model = key.starts_with("models.") || key.ends_with(".model");
    match kind {
        Kind::Models => model,
        Kind::Limits => !model,
        _ => false,
    }
}

pub struct Section {
    pub kind: Kind,
    read: Option<Read>,
    system: Option<System>,
    /// The roles, as the nav last gave them.
    roles: Vec<String>,
    /// The answer whose "Not what I said" was pressed, asking to be confirmed.
    pub confirming: Option<String>,
    /// A write is out.
    pub busy: bool,
    /// What the last write came to.
    pub line: Option<String>,
}

impl Section {
    pub(super) fn refresh(&mut self, read: Option<Read>, system: Option<System>) {
        self.read = read;
        self.system = system;
    }
}

pub fn open(st: &mut State, kind: Kind) {
    let (read, system) = settings::last(st);
    let roles = home::role_names(st);
    let section = Section { kind, read, system, roles, confirming: None, busy: false, line: None };
    super::push(st, Screen::Section(section));
}

fn find(st: &mut State) -> Option<&mut Section> {
    match st.top_mut() {
        Screen::Section(s) if s.kind == Kind::Answers => Some(s),
        _ => None,
    }
}

/// "Not what I said" pressed: asks first, since taking an answer back can park a ticket again.
fn ask(st: &mut State, decision: String) {
    if let Some(s) = find(st).filter(|s| !s.busy) {
        s.confirming = Some(decision);
    }
}

fn keep(st: &mut State) {
    if let Some(s) = find(st) {
        s.confirming = None;
    }
}

/// "Not what I said", confirmed: the answer stops counting.
fn retract(st: &mut State, decision: String) {
    let Some(s) = find(st) else {
        return;
    };
    if s.busy {
        return;
    }
    s.busy = true;
    s.confirming = None;
    s.line = Some("Sending".into());
    settings::send(st, move |f, o| client::retract(f, o, &decision), retracted);
}

fn retracted(screen: &mut Screen, answer: Result<String, crate::client::picture::WriteError>) {
    if let Screen::Section(s) = screen {
        s.busy = false;
        s.line = Some(settings::said(answer, "It no longer counts"));
    }
}

/// The longest a value is drawn on its row: a long list would leave the key no room. The editor
/// shows all of it.
const ROW_VALUE_MAX: usize = 24;

fn short(value: &str) -> String {
    if value.chars().count() <= ROW_VALUE_MAX {
        return value.to_owned();
    }
    let head: String = value.chars().take(ROW_VALUE_MAX - 1).collect();
    format!("{head}…")
}

/// A tier of a tiered step (`models.<step>.small`, `.normal`, `.deep`): the step and the tier.
fn tier(key: &str) -> Option<(&str, &str)> {
    let (step, tier) = key.rsplit_once('.')?;
    let step_is_models = step.starts_with("models.") && !step["models.".len()..].contains('.');
    (step_is_models && matches!(tier, "small" | "normal" | "deep")).then_some((step, tier))
}

/// The operating settings drawn as rows under `kind`. A tiered step has no row of its own: its
/// tiers are rows under its name.
pub fn rows(read: &Read, kind: Kind) -> impl Iterator<Item = &client::Operating> {
    let tiered: Vec<&str> = read.operating.iter().filter_map(|o| tier(&o.key)).map(|(step, _)| step).collect();
    read.operating
        .iter()
        .filter(move |o| holds(kind, &o.key) && !tiered.contains(&o.key.as_str()))
}

fn operating(s: &Section, read: &Read, k: &Kit) -> El {
    let mut out = col().w_full();
    let mut group = None;
    for o in rows(read, s.kind) {
        let label = match tier(&o.key) {
            Some((step, tier)) => {
                if group != Some(step) {
                    group = Some(step);
                    out = out.child(
                        text(step)
                            .font(k.ty.ui_medium)
                            .color(k.c.text_base)
                            .px(16.0)
                            .pt(8.0)
                            .key(format!("setting-group-{step}")),
                    );
                }
                tier
            }
            None => {
                group = None;
                &o.key
            }
        };
        let who = match (&o.set_by, &o.why) {
            (Some(by), Some(why)) => format!("Set by {by}: {why}"),
            (Some(by), None) => format!("Set by {by}"),
            _ => "The file's value".to_owned(),
        };
        let held = o.clone();
        out = out
            .child(
                line(format!("setting-{}", o.key), label, Some(short(&client::typed(&o.value))), false, k)
                    .on_press(move |st: &mut State| {
                        super::push(st, Screen::Setting(Setting::new(&held)))
                    }),
            )
            .child(
                text(format!("Default {}. {who}", client::typed(&o.default)))
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap()
                    .px(16.0)
                    .pb(8.0),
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
        .child(note(format!("{} of {limit} used", size(read.files.used_bytes)), k).key("files-used"))
        .child(note(format!("Kinds: {}", list("console.file_kinds")), k))
        .child(note(format!("Scripts run on: {}", list("console.file_script_hosts")), k))
        .child(note("Changed in the config file", k))
}

fn roles(s: &Section, k: &Kit) -> El {
    let mut out = col().w_full();
    for role in &s.roles {
        let r = role.clone();
        out = out.child(
            line(format!("settings-role-{role}"), &home::name(role), None, false, k)
                .on_press(move |st: &mut State| super::sheet::open(st, &r)),
        );
    }
    out
}

fn answers(s: &Section, system: &System, k: &Kit) -> El {
    let mut out = col().w_full();
    if system.recorded_answers.is_empty() {
        out = out.child(note("None in 30 days", k));
    }
    for a in &system.recorded_answers {
        let mut entry = col()
            .key(format!("answer-{}", a.decision))
            .w_full()
            .px(16.0)
            .py(8.0)
            .gap(4.0)
            .child(text(format!("“{}”", a.text)).font(k.ty.ui).color(k.c.text_base).wrap())
            .child(
                text(format!("Recorded by {} {}", home::name(&a.role), super::when(a.recorded_at)))
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap(),
            );
        entry = entry.child(if a.retracted {
            text("Taken back").font(k.ty.small).color(k.c.text_muted)
        } else if s.confirming.as_deref() == Some(a.decision.as_str()) {
            let d = a.decision.clone();
            col()
                .gap(8.0)
                .child(
                    text(format!(
                        "The answer stops counting. A ticket it let go on that has not merged waits on you again, and {} is told.",
                        home::name(&a.role)
                    ))
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap()
                    .key(format!("retract-ask-{}", a.decision)),
                )
                .child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .gap(8.0)
                        .child(
                            Button::new("Not what I said")
                                .variant(ButtonVariant::Danger)
                                .disabled(s.busy)
                                .on_press(move |st: &mut State| retract(st, d.clone()))
                                .build(k)
                                .key(format!("retract-confirm-{}", a.decision)),
                        )
                        .child(
                            Button::new("Cancel")
                                .on_press(keep)
                                .build(k)
                                .key(format!("retract-cancel-{}", a.decision)),
                        ),
                )
        } else {
            let d = a.decision.clone();
            row().child(
                Button::new("Not what I said")
                    .variant(ButtonVariant::Ghost)
                    .disabled(s.busy)
                    .on_press(move |st: &mut State| ask(st, d.clone()))
                    .build(k)
                    .key(format!("retract-{}", a.decision)),
            )
        });
        out = out.child(entry);
    }
    out
}

/// The nightly push's line on the Backups screen, and whether it is drawn as bad
/// (console-api.md, Settings, The record).
pub(super) fn nightly(b: &Backup) -> (String, bool) {
    match (b.nightly_ok, b.nightly_at) {
        (Some(false), Some(at)) => (format!("Nightly push failed, last worked {}", super::when(at)), true),
        (Some(false), None) => ("Nightly push failed, none has worked".to_owned(), true),
        (Some(true), Some(at)) => (format!("Nightly push {}", super::when(at)), false),
        _ => ("No nightly push yet".to_owned(), false),
    }
}

fn backups(system: &System, k: &Kit) -> El {
    let Some(b) = &system.backup else {
        return note("None yet", k);
    };
    let last = b.last_at.map_or("No copy yet".to_owned(), |at| format!("Last copy {}", super::when(at)));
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

pub fn view(s: &Section, k: &Kit, back: bool, _device: &Device) -> El {
    let body = match (s.kind, &s.read, &s.system) {
        (Kind::Models | Kind::Limits, Some(read), _) => operating(s, read, k),
        (Kind::Files, Some(read), _) => files(read, k),
        (Kind::Roles, _, _) => roles(s, k),
        (Kind::Answers, _, Some(system)) => answers(s, system, k),
        (Kind::Backups, _, Some(system)) => backups(system, k),
        _ => note("Could not read it", k),
    };
    let mut list = col().w_full().pt(8.0).pb(16.0).child(body);
    if let Some(l) = &s.line {
        list = list.child(note(l.clone(), k).key("section-line"));
    }
    col()
        .key("section")
        .w_full()
        .h_full()
        .child(settings::head(s.kind.title(), back, k))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
}

#[cfg(test)]
mod short_tests {
    use super::*;

    #[test]
    fn a_long_value_is_cut_on_its_row_so_the_key_keeps_its_room() {
        assert_eq!(short("7200"), "7200");
        let kinds = r#"["png","jpeg","webp","gif","pdf","html","svg","markdown","csv","json","text"]"#;
        let shown = short(kinds);
        assert_eq!(shown.chars().count(), ROW_VALUE_MAX);
        assert!(shown.ends_with('…'));
    }
}

#[cfg(test)]
mod nightly_tests {
    use super::*;
    use crate::ui::when;

    fn backup(nightly_at: Option<i64>, nightly_ok: Option<bool>) -> Backup {
        Backup { last_at: Some(1_796_220_000_000), target: "second disk".into(), nightly_at, nightly_ok }
    }

    const AT: i64 = 1_796_180_400_000;

    #[test]
    fn a_push_that_worked_reads_its_time() {
        assert_eq!(nightly(&backup(Some(AT), Some(true))), (format!("Nightly push {}", when(AT)), false));
    }

    #[test]
    fn a_failed_push_after_one_worked_is_bad_and_reads_when_one_last_worked() {
        assert_eq!(
            nightly(&backup(Some(AT), Some(false))),
            (format!("Nightly push failed, last worked {}", when(AT)), true)
        );
    }

    #[test]
    fn a_failed_push_with_none_ever_worked_is_bad() {
        assert_eq!(nightly(&backup(None, Some(false))), ("Nightly push failed, none has worked".into(), true));
    }

    #[test]
    fn no_push_yet_reads_so() {
        assert_eq!(nightly(&backup(None, None)), ("No nightly push yet".into(), false));
    }
}
