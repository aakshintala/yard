//! Settings (console-api.md Amendment (13)), reached from the bottom bar under 900 points
//! (Amendment 2026-12-08 (21)), from the left column from 900, and from "Settings…" in the Mac's
//! menu. It reads `GET /api/settings` and `GET /api/system` and draws five groups, each row
//! opening its screen, and a foot with the two versions and "Change address".

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::act::{self, Stopping};
use super::passkey::Passkey;
use super::picture::Picture;
use super::section::{self, Kind};
use super::stub::Stub;
use super::{Device, Screen, State, field, open_about};
use crate::client::Fetch;
use crate::client::picture::WriteError;
use crate::client::settings::{self as client, Settings as Read};
use crate::client::system::{self, System};

pub struct Settings {
    /// `None` until the reads land; then each read, `None` when it failed.
    pub read: Option<(Option<Read>, Option<System>)>,
}

/// A screen's head: Back when a screen is under it, then its title.
pub(super) fn head(title: &str, back: bool, k: &Kit) -> El {
    let mut bar = row().w_full().h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(super::back)
                .build(k)
                .key("back"),
        );
    }
    bar.child(
        text(title.to_owned())
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    )
}

/// Opens Settings: from the bottom bar under 900 points, from the foot of the left column from
/// 900, and from the Mac's menu.
pub fn open(st: &mut State) {
    super::open_place(st, Screen::Settings(Settings { read: None }));
    load(st);
}

/// The Mac's "Settings…" on Command-comma.
pub fn open_from_menu(st: &mut State, _: &mut Tx) {
    if !matches!(st.top(), Screen::Settings(_)) {
        open(st);
    }
}

/// Reads the settings and the system again, for Settings and any screen opened from it.
pub(super) fn load(st: &mut State) {
    let Some(origin) = st.kept() else {
        return;
    };
    super::run(
        st,
        move |f| (client::get(f, &origin).ok(), system::get(f, &origin).ok()),
        |st, (read, system), _| {
            for (_, screen) in &mut st.screens {
                match screen {
                    Screen::Settings(p) => p.read = Some((read.clone(), system.clone())),
                    Screen::Section(s) => s.refresh(read.clone(), system.clone()),
                    _ => {}
                }
            }
        },
    );
}

/// The settings and the system as Settings last read them.
pub(super) fn last(st: &State) -> (Option<Read>, Option<System>) {
    st.screens
        .iter()
        .find_map(|(_, s)| match s {
            Screen::Settings(p) => p.read.clone(),
            _ => None,
        })
        .unwrap_or_default()
}

/// Sends a write off the UI thread with the kept origin. `done` lands its answer, and then
/// Settings reads again, so every screen shows what the write changed.
pub(super) fn send(
    st: &mut State,
    job: impl FnOnce(&dyn Fetch, &str) -> Result<String, WriteError> + Send + 'static,
    done: fn(&mut State, Result<String, WriteError>),
) {
    let Some(origin) = st.kept() else {
        return done(st, Err(WriteError::NoAnswer));
    };
    let started = super::run(
        st,
        move |f| job(f, &origin),
        move |st, answer, _| {
            done(st, answer);
            load(st);
        },
    );
    if !started {
        done(st, Err(WriteError::NoAnswer));
    }
}

/// The line a write's answer leaves: the console's words, or why it was not done.
pub(super) fn said(answer: Result<String, WriteError>, done: &str) -> String {
    match answer {
        Ok(t) if t.is_empty() => done.to_owned(),
        Ok(t) => t,
        Err(e) => e.line(),
    }
}

/// `bytes` in the largest unit that holds it whole: "240 MB", "1 GB", "1.5 KB".
pub(super) fn size(bytes: u64) -> String {
    for (unit, n) in [("GB", 1u64 << 30), ("MB", 1 << 20), ("KB", 1 << 10)] {
        if bytes >= n {
            let v = format!("{:.1}", bytes as f64 / n as f64);
            return format!("{} {unit}", v.trim_end_matches(".0"));
        }
    }
    format!("{bytes} bytes")
}

fn open_picture(st: &mut State) {
    let hash = super::home::nav(st).and_then(|n| n.picture("owner").map(str::to_owned));
    super::push(st, Screen::Picture(Picture::new(hash)));
}

fn open_stub(name: &'static str) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| super::push(st, Screen::Stub(Stub::new(name)))
}

fn open_section(kind: Kind) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| section::open(st, kind)
}

fn open_stopping(which: Stopping) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| act::open(st, which)
}

/// "Add a device": the console's enrol page in the system browser (D-326-1).
fn add_device(st: &mut State, tx: &mut Tx) {
    if let Some(origin) = st.kept() {
        let _ = tx.open_url(&format!("{origin}/enrol"));
    }
}

pub(super) fn heading(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.small_medium)
        .color(k.c.text_faint)
        .px(16.0)
        .pt(16.0)
        .pb(4.0)
}

pub(super) fn note(words: impl Into<String>, k: &Kit) -> El {
    text(words.into())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .wrap()
        .px(16.0)
        .py(8.0)
}

/// A row that opens its screen: its label, what it holds now, and "›".
pub(super) fn line(key: String, label: &str, detail: Option<String>, red: bool, k: &Kit) -> El {
    let mut out = row()
        .key(key)
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .role("button")
        .label(label.to_owned())
        .child(
            text(label.to_owned())
                .font(k.ty.ui)
                .color(if red { k.c.danger.fg } else { k.c.text_base })
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    if let Some(d) = detail {
        out = out.child(text(d).font(k.ty.small).color(k.c.text_muted));
    }
    out.child(text("›").font(k.ty.ui).color(k.c.text_faint).a11y_hidden())
}

fn devices(system: Option<&System>, k: &Kit) -> El {
    let mut out = col().w_full().child(heading("This device and your others", k));
    match system {
        None => out = out.child(note("Could not read your passkeys", k)),
        Some(s) => {
            let shown: Vec<_> = s.passkeys.iter().filter(|p| p.kind != "unknown").collect();
            let only = s.passkeys.len() == 1;
            for p in shown {
                let used = p
                    .last_used_at
                    .map_or("Never used".to_owned(), |at| format!("Last used {}", super::when(at)));
                let held = p.clone();
                out = out.child(
                    line(format!("settings-passkey-{}", p.id), &p.label, Some(used), false, k)
                        .on_press(move |st: &mut State| {
                            super::push(st, Screen::Passkey(Passkey::new(&held, only)))
                        }),
                );
            }
        }
    }
    out.child(
        line("settings-add-device".into(), "Add a device", None, false, k).on_press_tx(add_device),
    )
}

fn running(read: Option<&Read>, k: &Kit) -> El {
    let mut out = col().w_full().child(heading("How Yard runs", k));
    let Some(s) = read else {
        return out.child(note("Could not read the settings", k));
    };
    let count = |kind: Kind| {
        let n = s.operating.iter().filter(|o| section::holds(kind, &o.key)).count();
        format!("{n} settings")
    };
    let files = s
        .kept("console.files_max_total_bytes")
        .and_then(serde_json::Value::as_u64)
        .map(|limit| format!("{} of {} used", size(s.files.used_bytes), size(limit)));
    out = out
        .child(
            line("settings-models".into(), "Models", Some(count(Kind::Models)), false, k)
                .on_press(open_section(Kind::Models)),
        )
        .child(
            line(
                "settings-limits".into(),
                "Limits and timeouts",
                Some(count(Kind::Limits)),
                false,
                k,
            )
            .on_press(open_section(Kind::Limits)),
        )
        .child(line("settings-files".into(), "Files", files, false, k).on_press(open_section(Kind::Files)))
        .child(line("settings-roles".into(), "Roles", None, false, k).on_press(open_section(Kind::Roles)));
    out
}

fn record(system: Option<&System>, k: &Kit) -> El {
    let out = col().w_full().child(heading("The record", k));
    let Some(s) = system else {
        return out.child(note("Could not read the record", k));
    };
    let answers = match s.recorded_answers.len() {
        0 => "None in 30 days".to_owned(),
        n => n.to_string(),
    };
    let backup = match s.backup.as_ref().and_then(|b| b.last_at) {
        Some(at) => format!("Last {}", super::when(at)),
        None => "None yet".to_owned(),
    };
    out.child(
        line("settings-answers".into(), "Answers recorded for you", Some(answers), false, k)
            .on_press(open_section(Kind::Answers)),
    )
    .child(
        line("settings-backups".into(), "Backups", Some(backup), false, k)
            .on_press(open_section(Kind::Backups)),
    )
}

fn stopping(k: &Kit) -> El {
    col()
        .w_full()
        .child(heading("Stopping things", k))
        .child(
            line("settings-restart-role".into(), "Restart a role", None, false, k)
                .on_press(open_stopping(Stopping::Role)),
        )
        .child(
            line("settings-stop-lane".into(), "Stop a lane", None, true, k)
                .on_press(open_stopping(Stopping::Lane)),
        )
        .child(
            line("settings-restart-workers".into(), "Restart the workers", None, true, k)
                .on_press(open_stopping(Stopping::Workers)),
        )
}

/// The foot: the app's version, which opens About, beside `yardd`'s, and "Change address".
fn foot(system: Option<&System>, device: &Device, k: &Kit) -> El {
    let yardd = system
        .and_then(|s| s.version.as_deref())
        .map_or("yardd: not read".to_owned(), |v| format!("yardd {v}"));
    col()
        .w_full()
        .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden())
        .child(
            row()
                .key("settings-foot")
                .w_full()
                .px(16.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .child(
                    Button::new(format!("Yard {}", device.info.version))
                        .variant(ButtonVariant::Ghost)
                        .on_press(open_about)
                        .build(k)
                        .key("settings-version"),
                )
                .child(
                    text(yardd)
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .key("settings-yardd"),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new("Change address")
                        .variant(ButtonVariant::Ghost)
                        .on_press(field::change_address)
                        .build(k)
                        .key("settings-address"),
                ),
        )
}

pub fn view(p: &Settings, k: &Kit, back: bool, device: &Device) -> El {
    let seen = col()
        .w_full()
        .child(heading("What you see", k))
        .child(
            line("settings-notifications".into(), "Notifications", None, false, k)
                .on_press(open_stub("Notifications")),
        )
        .child(
            line("settings-hidden".into(), "Hidden channels", None, false, k)
                .on_press(open_stub("Hidden channels")),
        )
        .child(
            line("settings-picture".into(), "Your picture", None, false, k).on_press(open_picture),
        );
    let (list, system) = match &p.read {
        None => (col().w_full().child(note("Reading", k)).child(seen), None),
        Some((read, system)) => (
            col()
                .w_full()
                .pb(16.0)
                .child(devices(system.as_ref(), k))
                .child(seen)
                .child(running(read.as_ref(), k))
                .child(record(system.as_ref(), k))
                .child(stopping(k)),
            system.as_ref(),
        ),
    };
    col()
        .key("settings")
        .w_full()
        .h_full()
        .child(head("Settings", back, k))
        .child(
            col()
                .key("settings-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(foot(system, device, k))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};
    use serde_json::{Value, json};

    use super::*;
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, compare, has, home_settled, kept, press, read, runtime, settings_open,
        texts, until,
    };

    fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        rt.click(key);
        rt.frame(1.0 / 60.0);
    }

    /// Settings on the iPhone, read.
    fn settings(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = home(fake, PHONE);
        settings_open(&mut rt);
        rt
    }

    /// Types `words` into the field `key` in place of what it holds.
    fn fill(rt: &mut Runtime<State>, key: &str, words: &str) {
        click(rt, key);
        press(rt, Key::End);
        for _ in 0..80 {
            press(rt, Key::Backspace);
        }
        for c in words.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    /// The writes sent, as `(url, body)`.
    fn sent(fake: &Fake) -> Vec<(String, Value)> {
        fake.written()
            .into_iter()
            .map(|(m, url, body)| {
                assert_eq!(m, Method::Json);
                (url, serde_json::from_slice(&body).unwrap())
            })
            .collect()
    }

    fn settled(rt: &mut Runtime<State>) {
        until(rt, |st| {
            st.screens.iter().all(|(_, s)| match s {
                Screen::Setting(s) => !s.busy,
                Screen::Passkey(p) => !p.busy,
                Screen::Act(a) => !a.busy,
                Screen::Section(s) => !s.busy,
                _ => true,
            })
        });
    }

    #[test]
    fn settings_holds_its_groups_and_each_row_opens_its_screen() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        let shown = texts(&rt);
        for words in [
            "This device and your others",
            "laptop",
            "phone",
            "Add a device",
            "What you see",
            "How Yard runs",
            "240 MB of 1 GB used",
            "The record",
            "Stopping things",
            "Yard 7.8.9",
            "yardd 0.1.0",
            "Change address",
        ] {
            assert!(shown.contains(&words.to_owned()), "{words} in {shown:?}");
        }
        for (row, screen) in [
            ("settings-passkey-2", "passkey"),
            ("settings-notifications", "stub"),
            ("settings-hidden", "stub"),
            ("settings-picture", "picture"),
            ("settings-models", "section"),
            ("settings-limits", "section"),
            ("settings-files", "section"),
            ("settings-roles", "section"),
            ("settings-answers", "section"),
            ("settings-backups", "section"),
            ("settings-restart-role", "act"),
            ("settings-stop-lane", "act"),
            ("settings-restart-workers", "act"),
        ] {
            click(&mut rt, row);
            assert!(has(&rt, screen), "{row} opens {screen}");
            click(&mut rt, "back");
            assert!(has(&rt, "settings"), "back from {row}");
        }
        click(&mut rt, "settings-notifications");
        assert!(texts(&rt).contains(&"Not built yet".to_owned()), "Notifications is a stub");
        assert!(fake.written().is_empty(), "opening a row sends nothing");
    }

    #[test]
    fn an_empty_group_says_so_on_its_row_and_still_opens() {
        let fake = Arc::new(Fake::console());
        let mut system: Value = serde_json::from_str(crate::fixtures::system::SYSTEM).unwrap();
        system["recorded_answers"] = json!([]);
        fake.serve("/api/system", system.to_string());
        let mut rt = settings(&fake);
        assert!(texts(&rt).contains(&"None in 30 days".to_owned()));
        click(&mut rt, "settings-answers");
        assert!(has(&rt, "section") && texts(&rt).contains(&"None in 30 days".to_owned()));
    }

    #[test]
    fn on_the_mac_settings_opens_from_the_menu_beside_home() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, MAC);
        // The menu item's action, as Command-comma runs it.
        rt.update(open_from_menu);
        until(&mut rt, |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()));
        assert!(has(&rt, "settings") && has(&rt, "home"));
        compare(&mut rt, "settings-mac");
    }

    #[test]
    fn add_a_device_opens_the_enrol_page_in_the_browser() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-add-device");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.take_url_requests(), [format!("{KEPT}/enrol")]);
    }

    #[test]
    fn change_address_opens_the_field_holding_the_kept_address() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-address");
        let typed = read(&mut rt, |st| match st.top() {
            Screen::Field(f) => Some(f.edit.text.clone()),
            _ => None,
        });
        assert_eq!(typed.as_deref(), Some(KEPT));
    }

    /// Limits and timeouts, then `limits.pass_errors`.
    fn pass_errors(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = settings(fake);
        click(&mut rt, "settings-limits");
        click(&mut rt, "setting-limits.pass_errors");
        assert!(has(&rt, "setting"));
        rt
    }

    #[test]
    fn an_operating_setting_is_set_and_cleared() {
        let fake = Arc::new(Fake::console());
        let mut rt = pass_errors(&fake);
        let shown = texts(&rt);
        assert!(shown.contains(&"1 to 20".to_owned()), "the bound beside a number: {shown:?}");
        compare(&mut rt, "setting-phone");
        fill(&mut rt, "setting-value", "4");
        fill(&mut rt, "setting-why", "calmer");
        click(&mut rt, "setting-set");
        settled(&mut rt);
        fill(&mut rt, "setting-why", "back to normal");
        click(&mut rt, "setting-clear");
        settled(&mut rt);
        let url = format!("{KEPT}/api/settings");
        assert_eq!(
            sent(&fake),
            [
                (url.clone(), json!({"key": "limits.pass_errors", "value": "4", "why": "calmer"})),
                (url, json!({"key": "limits.pass_errors", "clear": true, "why": "back to normal"})),
            ]
        );
    }

    #[test]
    fn a_setting_is_not_sent_without_a_why() {
        let fake = Arc::new(Fake::console());
        let mut rt = pass_errors(&fake);
        click(&mut rt, "setting-set");
        assert!(fake.written().is_empty());
        assert!(texts(&rt).contains(&"Say why you are changing it".to_owned()));
    }

    #[test]
    fn the_consoles_refusal_shows_under_the_field_in_its_words() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(
            400,
            r#"{"ok":false,"error":"refused","detail":"limits.pass_errors must be 1 to 20"}"#,
        );
        let mut rt = pass_errors(&fake);
        fill(&mut rt, "setting-value", "99");
        fill(&mut rt, "setting-why", "test");
        click(&mut rt, "setting-set");
        settled(&mut rt);
        assert!(has(&rt, "setting-refused"));
        assert!(texts(&rt).contains(&"limits.pass_errors must be 1 to 20".to_owned()));
        compare(&mut rt, "setting-refused-phone");
    }

    #[test]
    fn a_setting_that_is_not_a_number_shows_no_bound() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-models");
        click(&mut rt, "setting-models.fix");
        assert!(!has(&rt, "setting-bound"));
        let held = read(&mut rt, |st| match st.top() {
            Screen::Setting(s) => s.value.text.clone(),
            _ => String::new(),
        });
        assert_eq!(held, r#"["fiber/codex/gpt-6.1-terra","claude-sonnet-5-5"]"#);
    }

    #[test]
    fn the_stopping_controls_send_nothing_until_confirm() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);

        click(&mut rt, "settings-restart-role");
        assert!(fake.written().is_empty(), "the row only opens the sheet");
        click(&mut rt, "act-confirm");
        assert!(fake.written().is_empty(), "no role picked");
        click(&mut rt, "pick-design");
        click(&mut rt, "act-confirm");
        settled(&mut rt);
        click(&mut rt, "back");

        click(&mut rt, "settings-stop-lane");
        click(&mut rt, "pick-t-41");
        click(&mut rt, "act-confirm");
        assert!(texts(&rt).contains(&"Say why you are stopping it".to_owned()));
        fill(&mut rt, "act-why", "wrong plan");
        compare(&mut rt, "stop-lane-phone");
        click(&mut rt, "act-confirm");
        settled(&mut rt);
        click(&mut rt, "back");

        click(&mut rt, "settings-restart-workers");
        assert_eq!(fake.written().len(), 2, "the sheet opens; nothing more is sent");
        click(&mut rt, "act-confirm");
        settled(&mut rt);

        let action = |a: &str| format!("{KEPT}/api/actions/{a}");
        assert_eq!(
            sent(&fake),
            [
                (action("restart-role"), json!({"role": "design"})),
                (action("stop-lane"), json!({"ticket": "t-41", "why": "wrong plan"})),
                (action("restart-workers"), json!({})),
            ]
        );
    }

    #[test]
    fn a_passkey_is_renamed_and_removed_by_its_id() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-passkey-2");
        fill(&mut rt, "passkey-label", "work laptop");
        click(&mut rt, "passkey-rename");
        settled(&mut rt);
        click(&mut rt, "passkey-remove");
        settled(&mut rt);
        let url = format!("{KEPT}/api/passkeys/2");
        assert_eq!(
            sent(&fake),
            [(url.clone(), json!({"label": "work laptop"})), (url, json!({"remove": true}))]
        );
    }

    #[test]
    fn the_last_passkey_cannot_be_removed() {
        let fake = Arc::new(Fake::console());
        let mut system: Value = serde_json::from_str(crate::fixtures::system::SYSTEM).unwrap();
        system["passkeys"].as_array_mut().unwrap().truncate(1);
        fake.serve("/api/system", system.to_string());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-passkey-2");
        click(&mut rt, "passkey-remove");
        assert!(fake.written().is_empty());
        assert!(texts(&rt).contains(&"Your only passkey cannot be removed".to_owned()));
    }

    #[test]
    fn not_what_i_said_takes_an_answer_back() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true,"text":"It no longer counts","reparked":null}"#);
        let mut rt = settings(&fake);
        click(&mut rt, "settings-answers");
        assert!(!has(&rt, "retract-D-P412-1"), "a retracted answer has no button");
        click(&mut rt, "retract-D-131-1");
        settled(&mut rt);
        assert_eq!(sent(&fake), [(format!("{KEPT}/api/decisions/D-131-1/retract"), json!({}))]);
        assert!(texts(&rt).contains(&"It no longer counts".to_owned()));
    }

    #[test]
    fn sizes_read_in_the_largest_whole_unit() {
        assert_eq!(size(251_658_240), "240 MB");
        assert_eq!(size(1 << 30), "1 GB");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(10), "10 bytes");
    }
}
