//! Settings (console-api.md Amendment (13)), reached from the bottom bar under 900 points
//! (Amendment 2026-12-08 (21)), from the left column from 900, and from "Settings…" in the Mac's
//! menu. It reads `GET /api/settings`, `GET /api/system` and `GET /api/push` and draws five
//! groups, each a heading over a box of rows (the text size is changed on its row, the others open
//! their screen), and a foot with the two versions and "Change address".

use crate::ui::Fit as _;
use std::sync::Arc;

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::act::{self, Stopping};
use super::notifications::Notifications;
use super::passkey::Passkey;
use super::picture::Picture;
use super::section::{self, Kind};
use super::{Device, Screen, State, field, open_about};
use crate::client::Fetch;
use crate::client::picture::WriteError;
use crate::client::push::{self, Push};
use crate::client::settings::{self as client, Settings as Read};
use crate::client::system::{self, System};

pub(crate) struct Settings {
    /// `None` until the reads land; then each read, `None` when it failed.
    pub(crate) read: Option<(Option<Read>, Option<System>)>,
    /// `GET /api/push`: whether push to the app is off, the switches and the devices. `None`
    /// when the read failed.
    pub(crate) push: Option<Push>,
    /// The console's address, as kept, shown at the foot.
    pub(crate) origin: String,
}

/// A screen's head: Back when a screen is under it, then its title.
pub(super) fn head(title: &str, back: bool, k: &Kit) -> El {
    let mut bar = row().w_full().min_h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(super::icons::back(k));
    }
    bar.child(
        text(title.to_owned())
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .fit(k),
    )
}

/// [`head`] for a pane drawn as a card or not, by `device`.
fn head_in(title: &str, quiet: &str, back: bool, k: &Kit, device: &Device) -> El {
    let mut bar = super::card::bar(device);
    if back {
        bar = bar.child(super::icons::back(k));
    }
    let title = super::card::title(title, device, k).min_w(0.0).fit(k);
    if super::card::on(device) {
        return bar.child(super::card::words(
            title,
            super::card::quiet(quiet, device, k),
        ));
    }
    bar.child(title.grow(1.0))
}

/// Opens Settings: from the gear at the top right of home under 900 points, from the foot of
/// the left column from 900, and from the Mac's menu.
pub(crate) fn open(st: &mut State) {
    let origin = st.kept().unwrap_or_default();
    let settings = Settings {
        read: None,
        push: None,
        origin,
    };
    super::open_place(st, Screen::Settings(settings));
    load(st);
}

/// The Mac's "Settings…" on Command-comma. An open thread is kept, not closed (app.md, On the
/// Mac): from 900 points it is not drawn while Settings shows, and is back when another place
/// is picked (console-api.md, Moving about), as System keeps it. Below 900 it would be the only
/// screen, so Settings opens over it and Back returns to it.
pub(crate) fn open_from_menu(st: &mut State, _: &mut Tx) {
    if st.open().any(|s| matches!(s, Screen::Settings(_))) {
        return;
    }
    if st.width.get() >= super::WIDE {
        open(st);
    } else {
        let origin = st.kept().unwrap_or_default();
        super::push(
            st,
            Screen::Settings(Settings {
                read: None,
                push: None,
                origin,
            }),
        );
        load(st);
    }
}

/// Reads the settings and the system again, for Settings and any screen opened from it. Only
/// the newest read lands, and only for the address it was made for: a slow read that ends after
/// a later one, or after the address changed, would show what is no longer so.
pub(super) fn load(st: &mut State) {
    let Some(origin) = st.kept() else {
        return;
    };
    st.settings_read += 1;
    let this = st.settings_read;
    let from = origin.clone();
    super::run(
        st,
        move |f| {
            let push = push::get(f, &origin).ok();
            (
                (client::get(f, &origin).ok(), system::get(f, &origin).ok()),
                push,
            )
        },
        move |st, ((read, system), push), _| land_read(st, this, &from, read, system, push),
    );
}

/// What a read of Settings gave, for every screen that shows it. A read that is not the newest,
/// or that was made for another address, changes nothing.
fn land_read(
    st: &mut State,
    this: u64,
    from: &str,
    read: Option<Read>,
    system: Option<System>,
    push: Option<Push>,
) {
    if st.settings_read != this || st.kept().as_deref() != Some(from) {
        return;
    }
    #[cfg(test)]
    {
        st.settings_landed = this;
    }
    for (_, screen) in &mut st.screens {
        match screen {
            Screen::Settings(p) => {
                p.read = Some((read.clone(), system.clone()));
                p.push.clone_from(&push);
            }
            // A write that is out ends with a read of its own, so a read that lands meanwhile
            // would only show what the write is about to change.
            Screen::Notifications(n) => {
                if push.is_some() && !n.busy {
                    n.push.clone_from(&push);
                }
            }
            Screen::Section(s) => s.refresh(read.clone(), system.clone()),
            Screen::Setting(s) => s.refresh(read.as_ref()),
            _ => {}
        }
    }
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

/// A write, as `send` keeps it so a refused one can be made once more.
type Job = Arc<dyn Fn(&dyn Fetch, &str) -> Result<String, WriteError> + Send + Sync>;

/// Sends a write off the UI thread with the kept origin, for the screen drawn. `done` lands its
/// answer on that screen, if it is still open: one that has gone, or been replaced by another of
/// the same kind, is not touched. Then Settings reads again, so every screen shows what the
/// write changed. A 401 `sign_in` opens the sign-in sheet, and the write is sent once more when
/// it is signed in (app.md, Sign-in); the screen stays as it was meanwhile.
pub(super) fn send(
    st: &mut State,
    job: impl Fn(&dyn Fetch, &str) -> Result<String, WriteError> + Send + Sync + 'static,
    done: fn(&mut Screen, Result<String, WriteError>),
) {
    let id = *st.nav.top();
    dispatch(st, id, Arc::new(job), done, false);
}

fn dispatch(
    st: &mut State,
    id: u64,
    job: Job,
    done: fn(&mut Screen, Result<String, WriteError>),
    again: bool,
) {
    let Some(origin) = st.kept() else {
        return land(st, id, done, Err(WriteError::NoAnswer));
    };
    let held = Arc::clone(&job);
    let started = super::run(
        st,
        move |f| held(f, &origin),
        move |st, answer, _| match answer {
            Err(WriteError::SignIn) if !again => {
                let then: super::signin::Again = Box::new(move |st, signed| {
                    if signed {
                        dispatch(st, id, job, done, true);
                    } else {
                        land(st, id, done, Err(WriteError::SignIn));
                    }
                });
                super::signin::refused(st, then);
            }
            answer => {
                land(st, id, done, answer);
                load(st);
            }
        },
    );
    if !started {
        land(st, id, done, Err(WriteError::NoAnswer));
    }
}

fn land(
    st: &mut State,
    id: u64,
    done: fn(&mut Screen, Result<String, WriteError>),
    answer: Result<String, WriteError>,
) {
    if let Some((_, screen)) = st.screens.iter_mut().find(|(i, _)| *i == id) {
        done(screen, answer);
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

/// Notifications, with what Settings read of `GET /api/push`. `read` is false while Settings is
/// still reading, when `app_off` is not known yet: the press then does nothing, so it cannot
/// offer to turn on a push that is off.
fn open_notifications(read: bool, push: Option<Push>) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if read {
            let status = st.notify.clone();
            let label = super::notify::label(st);
            super::push(
                st,
                Screen::Notifications(Notifications::new(push.clone(), status, label)),
            );
        }
    }
}

fn open_section(kind: Kind) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| section::open(st, kind)
}

fn open_stopping(which: Stopping) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| act::open(st, which)
}

/// "Add a device": the "Enrol with a code" sheet, which reads the passkey list again once the
/// passkey is added (D-790-1).
fn add_device(st: &mut State) {
    super::enrol::open(st, super::enrol::From::Settings);
}

pub(super) fn heading(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.small_medium)
        .color(k.c.text_faint)
        .wrap()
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

/// A row that opens its screen: its label, what it holds now, and a chevron pointing right.
pub(super) fn line(key: String, label: &str, detail: Option<String>, red: bool, k: &Kit) -> El {
    line_inked(key, label, detail, red, false, false, k)
}

/// A `line` that is one choice of several: a tick stands before the chosen one's name.
pub(super) fn choice(key: String, label: &str, picked: bool, k: &Kit) -> El {
    line_inked(key, label, None, false, false, picked, k).a11y_selected(picked)
}

/// A row as `line` draws it, its detail drawn as bad when `bad`.
fn line_inked(
    key: String,
    label: &str,
    detail: Option<String>,
    red: bool,
    bad: bool,
    ticked: bool,
    k: &Kit,
) -> El {
    let mut out = row()
        .key(key)
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .role("button")
        .label(label.to_owned());
    if ticked {
        out = out.child(super::icons::mark(
            &super::icons::CHECK,
            k.ty.ui.size,
            k.c.text_base,
        ));
    }
    out = out.child(
        text(label.to_owned())
            .font(k.ty.ui)
            .color(if red { k.c.danger.fg } else { k.c.text_base })
            .grow(1.0)
            .min_w(0.0)
            .fit(k),
    );
    if let Some(d) = detail {
        out = out.child(text(d).font(k.ty.small).color(if bad {
            k.c.danger.fg
        } else {
            k.c.text_muted
        }));
    }
    out.child(super::icons::mark(
        &super::icons::OPENS,
        super::icons::GLYPH,
        k.c.text_faint,
    ))
}

/// The most a column of Settings is wide, in points at 100% text.
const COLUMN: f32 = 680.0;

/// [`COLUMN`] at the size `k` draws its text.
fn column_max(k: &Kit) -> f32 {
    COLUMN * super::text_size::grown(k)
}

/// The width `column` gives its content on `device`.
fn column_width(k: &Kit, device: &Device) -> f32 {
    match super::card::on(device) {
        true => device.pane[0].min(column_max(k)),
        false => device.pane[0],
    }
}

/// `content`, of Settings or a screen opened from it: from 900 points centred in a column at most
/// [`COLUMN`] points wide, which grows with the text size. Narrower, it is as it was.
pub(super) fn column(content: El, k: &Kit, device: &Device) -> El {
    if !super::card::on(device) {
        return content;
    }
    row()
        .w_full()
        .shrink_by(0.0)
        .justify_center()
        .child(content.max_w(column_max(k)))
}

fn hairline(k: &Kit) -> El {
    el().w_full()
        .h(1.0)
        .shrink_by(0.0)
        .fill(k.c.border_muted)
        .a11y_hidden()
}

/// One of Settings' groups: its heading above a bordered box of its rows.
pub(super) fn group(title: &str, rows: Vec<El>, k: &Kit) -> El {
    let mut held = col().w_full().radius(8.0).border(1.0, k.c.border_muted);
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            held = held.child(hairline(k));
        }
        held = held.child(row);
    }
    col()
        .w_full()
        .key(title.to_owned())
        .child(
            text(title.to_owned())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap()
                .px(16.0)
                .pt(16.0)
                .pb(6.0),
        )
        .child(col().w_full().px(16.0).child(held))
}

/// "Text size", changed on its row: smaller, the size of the app's row text in points at this
/// step with the device's own size left out (which a press returns to the default), and larger.
fn text_size(step: u32, k: &Kit) -> El {
    let (up, down) = super::text_size::room(step);
    let points = super::text_size::points(step);
    let control = row()
        .gap(4.0)
        .center_y()
        .child(
            super::icons::glyph(&super::icons::MINUS, "Smaller text")
                .disabled(!down)
                .on_press(super::text_size::smaller)
                .build(k)
                .key("text-size-smaller"),
        )
        .child(
            Button::new(points.to_string())
                .variant(ButtonVariant::Ghost)
                .on_press(super::text_size::actual)
                .build(k)
                .label(format!("Text size, {points} points"))
                .min_w(super::icons::TARGET)
                .min_h(super::icons::TARGET)
                .key("text-size-value"),
        )
        .child(
            super::icons::glyph(&super::icons::PLUS, "Larger text")
                .disabled(!up)
                .on_press(super::text_size::larger)
                .build(k)
                .key("text-size-larger"),
        );
    row()
        .key("settings-text-size")
        .w_full()
        .flex_wrap()
        .px(16.0)
        .py(2.0)
        .gap(8.0)
        .center_y()
        .child(
            text("Text size")
                .font(k.ty.ui)
                .color(k.c.text_base)
                .grow(1.0)
                .wrap(),
        )
        .child(control)
}

fn devices(system: Option<&System>, k: &Kit) -> El {
    let mut rows = Vec::new();
    match system {
        None => rows.push(note("Could not read your passkeys", k)),
        Some(s) => {
            let only = s.passkeys.len() == 1;
            for p in &s.passkeys {
                let used = p.last_used_at.map_or("Never used".to_owned(), |at| {
                    format!("Last used {}", super::when(at))
                });
                let held = p.clone();
                rows.push(
                    line(
                        format!("settings-passkey-{}", p.id),
                        &p.label,
                        Some(used),
                        false,
                        k,
                    )
                    .on_press(move |st: &mut State| {
                        super::push(st, Screen::Passkey(Passkey::new(&held, only)))
                    }),
                );
            }
        }
    }
    rows.push(
        line("settings-add-device".into(), "Add a device", None, false, k).on_press(add_device),
    );
    group("Your devices", rows, k)
}

fn running(read: Option<&Read>, k: &Kit) -> El {
    let title = "How Yard runs";
    let Some(s) = read else {
        return group(title, vec![note("Could not read the settings", k)], k);
    };
    let count = |kind: Kind| {
        let n = section::rows(s, kind).count();
        format!("{n} settings")
    };
    let files = s
        .kept("console.files_max_total_bytes")
        .and_then(serde_json::Value::as_u64)
        .map(|limit| format!("{} of {} used", size(s.files.used_bytes), size(limit)));
    let rows = vec![
        line(
            "settings-models".into(),
            "Models",
            Some(count(Kind::Models)),
            false,
            k,
        )
        .on_press(open_section(Kind::Models)),
        line(
            "settings-limits".into(),
            "Limits and timeouts",
            Some(count(Kind::Limits)),
            false,
            k,
        )
        .on_press(open_section(Kind::Limits)),
        line("settings-files".into(), "Files", files, false, k).on_press(open_section(Kind::Files)),
    ];
    group(title, rows, k)
}

fn record(system: Option<&System>, k: &Kit) -> El {
    let title = "The record";
    let Some(s) = system else {
        return group(title, vec![note("Could not read the record", k)], k);
    };
    let answers = match s.recorded_answers.len() {
        0 => "None in 30 days".to_owned(),
        n => n.to_string(),
    };
    let last = match s.backup.as_ref().and_then(|b| b.last_at) {
        Some(at) => format!("Last {}", super::when(at)),
        None => "None yet".to_owned(),
    };
    // A failed nightly push shows on the row, drawn as bad, without opening it.
    let failed = s
        .backup
        .as_ref()
        .is_some_and(|b| b.nightly_ok == Some(false));
    let backup = if failed {
        format!("{last} · nightly push failed")
    } else {
        last
    };
    let rows = vec![
        line(
            "settings-answers".into(),
            "Answers recorded for you",
            Some(answers),
            false,
            k,
        )
        .on_press(open_section(Kind::Answers)),
        line_inked(
            "settings-backups".into(),
            "Backups",
            Some(backup),
            false,
            failed,
            false,
            k,
        )
        .on_press(open_section(Kind::Backups)),
    ];
    group(title, rows, k)
}

fn stopping(k: &Kit) -> El {
    let rows = vec![
        line(
            "settings-restart-role".into(),
            "Restart a role",
            None,
            false,
            k,
        )
        .on_press(open_stopping(Stopping::Role)),
        line("settings-stop-lane".into(), "Stop a lane", None, true, k)
            .on_press(open_stopping(Stopping::Lane)),
        line(
            "settings-restart-workers".into(),
            "Restart the workers",
            None,
            true,
            k,
        )
        .on_press(open_stopping(Stopping::Workers)),
    ];
    group("Stopping things", rows, k)
}

/// The foot: the app's version, which opens About, beside `yardd`'s and the console's address,
/// and "Change address" (console-api.md, Settings' foot).
fn foot(system: Option<&System>, origin: &str, device: &Device, k: &Kit) -> El {
    let yardd = system
        .and_then(|s| s.version.as_deref())
        .map_or("yardd: not read".to_owned(), |v| format!("yardd {v}"));
    col().w_full().child(hairline(k)).child(column(
        row()
            .key("settings-foot")
            .w_full()
            .flex_wrap()
            .px(16.0)
            .py(8.0)
            .gap(8.0)
            .center_y()
            .child(
                super::wrapping(format!("Yard {}", device.info.version), k, |b| {
                    b.variant(ButtonVariant::Ghost).on_press(open_about)
                })
                .key("settings-version"),
            )
            .child(
                text(yardd)
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .key("settings-yardd"),
            )
            .child(
                text(origin.to_owned())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .min_w(0.0)
                    .fit(k)
                    .key("settings-origin"),
            )
            .child(el().grow(1.0))
            .child(
                super::wrapping("Change address".into(), k, |b| {
                    b.variant(ButtonVariant::Ghost)
                        .on_press(field::change_address)
                })
                .key("settings-address"),
            ),
        k,
        device,
    ))
}

pub(crate) fn view(p: &Settings, k: &Kit, back: bool, device: &Device) -> El {
    // Inside the section's padding and border.
    let inside = column_width(k, device) - 34.0;
    let seen = group(
        "What you see",
        vec![
            super::theme::row(device.theme, k, inside),
            text_size(device.text_size, k),
            line(
                "settings-notifications".into(),
                "Notifications",
                None,
                false,
                k,
            )
            .on_press(open_notifications(p.read.is_some(), p.push.clone())),
            line("settings-hidden".into(), "Hidden channels", None, false, k)
                .on_press(super::hidden::open),
            line("settings-picture".into(), "Your picture", None, false, k).on_press(open_picture),
        ],
        k,
    );
    // "What you see" is first before and after the reads, so nothing above it moves.
    let mut list = col().w_full().pb(16.0).child(seen);
    let system = match &p.read {
        None => {
            list = list.child(note("Reading", k));
            None
        }
        Some((read, system)) => {
            list = list
                .child(running(read.as_ref(), k))
                .child(record(system.as_ref(), k))
                .child(devices(system.as_ref(), k))
                .child(stopping(k));
            system.as_ref()
        }
    };
    col()
        .key("settings")
        .w_full()
        .h_full()
        .child(head_in(
            "Settings",
            "This device and the console",
            back,
            k,
            device,
        ))
        .children(super::card::on(device).then(|| super::card::rule(device, k)))
        .child(super::card::follow(
            col()
                .key("settings-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(column(list, k, device)),
            device,
        ))
        .child(
            // At the very largest text the foot takes more than the screen: it keeps at most a
            // third of the height and scrolls, so the rows above it keep theirs.
            col()
                .key("settings-foot-hold")
                .w_full()
                .shrink_by(0.0)
                .max_h(device.pane[1] / 3.0)
                .scroll(ScrollSpec::default())
                .child(foot(system, &p.origin, device, k)),
        )
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::Arc;

    use rune::prefs::Prefs;
    use rune::{Key, Runtime};
    use serde_json::{Value, json};

    use super::*;
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, click, compare, has, home_settled, kept, press, read, rect, runtime,
        settings_open, texts, until,
    };

    fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    /// Scrolls the list the row `key` is in (Settings', or a section's) until the row shows.
    pub(crate) fn reach(rt: &mut Runtime<State>, key: &str) {
        for _ in 0..24 {
            let Some(e) = crate::ui_tests::element(rt, key) else {
                return;
            };
            let screen = crate::ui_tests::element(rt, "kit-root")
                .expect("the kit's root")
                .rect;
            if e.visible[3] >= e.rect[3]
                && e.rect[1] >= 0.0
                && e.rect[1] + e.rect[3] <= screen[3] - 66.0
            {
                return;
            }
            // Wheel over the list, even when the row is entirely outside the window.
            let (x, y) = (screen[2] / 2.0, screen[3] / 2.0);
            rt.wheel(x, y, if e.rect[1] < y { 300.0 } else { -300.0 });
            for _ in 0..40 {
                rt.frame(1.0 / 60.0);
            }
        }
    }

    /// Settings on the iPhone, read.
    pub(crate) fn settings(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = home(fake, PHONE);
        settings_open(&mut rt);
        rt
    }

    /// Types `words` into the field `key` in place of what it holds.
    pub(crate) fn fill(rt: &mut Runtime<State>, key: &str, words: &str) {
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
    pub(crate) fn sent(fake: &Fake) -> Vec<(String, Value)> {
        fake.written()
            .into_iter()
            .map(|(m, url, body)| {
                assert_eq!(m, Method::Json);
                (url, serde_json::from_slice(&body).unwrap())
            })
            .collect()
    }

    /// Every write is done and the read after it has landed.
    pub(crate) fn settled(rt: &mut Runtime<State>) {
        until(rt, |st| {
            st.settings_landed == st.settings_read
                && st.screens.iter().all(|(_, s)| match s {
                    Screen::Setting(s) => !s.busy,
                    Screen::Passkey(p) => !p.busy,
                    Screen::Act(a) => !a.busy && !a.reading,
                    Screen::Section(s) => !s.busy(),
                    Screen::Notifications(n) => !n.busy,
                    _ => true,
                })
        });
    }

    #[test]
    fn settings_holds_its_groups_and_each_row_opens_its_screen() {
        let fake = Arc::new(Fake::console());
        // Push to the app is on: Notifications offers to turn them on for this device.
        fake.serve(
            "/api/push",
            json!({"app_off": null, "app_key_refused": false, "devices": []}).to_string(),
        );
        let mut rt = settings(&fake);
        let shown = texts(&rt);
        for words in [
            "Your devices",
            "laptop",
            "phone",
            "Add a device",
            "What you see",
            "How Yard runs",
            "240 MB of 4.7 GB used",
            "The record",
            "Stopping things",
            "Yard 7.8.9",
            "yardd 0.1.0",
            "https://yard.example.ts.net",
            "Change address",
        ] {
            assert!(shown.contains(&words.to_owned()), "{words} in {shown:?}");
        }
        // The console's address sits beside the versions at the foot.
        let (yardd, origin) = (rect(&rt, "settings-yardd"), rect(&rt, "settings-origin"));
        assert!(
            origin[1] < yardd[1] + yardd[3] + 8.0,
            "{yardd:?} {origin:?}"
        );
        for (row, screen) in [
            ("settings-passkey-2", "passkey"),
            ("settings-notifications", "notifications"),
            ("settings-hidden", "hidden"),
            ("settings-picture", "picture"),
            ("settings-models", "section"),
            ("settings-limits", "section"),
            ("settings-files", "section"),
            ("settings-answers", "section"),
            ("settings-backups", "section"),
            ("settings-restart-role", "act"),
            ("settings-stop-lane", "act"),
            ("settings-restart-workers", "act"),
        ] {
            reach(&mut rt, row);
            click(&mut rt, row);
            assert!(has(&rt, screen), "{row} opens {screen}");
            click(&mut rt, "back");
            assert!(has(&rt, "settings"), "back from {row}");
        }
        reach(&mut rt, "settings-notifications");
        click(&mut rt, "settings-notifications");
        assert!(
            texts(&rt).contains(&"Turn on notifications".to_owned()),
            "{:?}",
            texts(&rt)
        );
        assert!(fake.written().is_empty(), "opening a row sends nothing");
    }

    #[test]
    fn notifications_with_push_to_the_app_off_shows_the_line_yardd_sends() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/push", crate::fixtures::push::PUSH_OFF);
        let off: Value = serde_json::from_str(crate::fixtures::push::PUSH_OFF).unwrap();
        let off = off["app_off"].as_str().unwrap().to_owned();
        let mut rt = settings(&fake);
        reach(&mut rt, "settings-notifications");
        click(&mut rt, "settings-notifications");
        let shown = texts(&rt);
        assert!(shown.contains(&off), "the sheet draws app_off: {shown:?}");
        assert!(
            !shown.contains(&"Not built yet".to_owned()),
            "not the stub: {shown:?}"
        );
        assert!(has(&rt, "notifications"), "the sheet is open: {shown:?}");
        // The off line stands in for the app's devices; the console's pages stay listed (t-306).
        assert!(
            shown.contains(&"iPhone, Safari".to_owned()),
            "the page is listed: {shown:?}"
        );
        assert!(
            !shown.contains(&"Turn on".to_owned()),
            "no Turn on: {shown:?}"
        );
        compare(&mut rt, "notifications-off-phone");
    }

    #[test]
    fn notifications_pressed_while_the_read_is_out_opens_nothing_then_shows_the_line() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/push", crate::fixtures::push::PUSH_OFF);
        fake.hold_reads("/api/push");
        let mut rt = home(&fake, PHONE);
        crate::ui_tests::tap(&mut rt, "home-settings");
        rt.frame(1.0 / 60.0);
        until(&mut rt, |st| matches!(st.top(), Screen::Settings(_)));
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Settings(s) if s.read.is_none())
        ));
        click(&mut rt, "settings-notifications");
        assert!(has(&rt, "settings") && !has(&rt, "stub") && !has(&rt, "notifications"));
        fake.release_reads();
        settled(&mut rt);
        click(&mut rt, "settings-notifications");
        assert!(
            has(&rt, "notifications"),
            "the line shows once the read has landed"
        );
        assert!(!texts(&rt).contains(&"Not built yet".to_owned()));
    }

    #[test]
    fn notifications_when_the_push_read_fails_offers_to_turn_them_on() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/push", "not json");
        let mut rt = settings(&fake);
        reach(&mut rt, "settings-notifications");
        click(&mut rt, "settings-notifications");
        assert!(has(&rt, "notifications"));
        assert!(
            texts(&rt).contains(&"Turn on notifications".to_owned()),
            "{:?}",
            texts(&rt)
        );
    }

    #[test]
    fn a_later_read_that_says_push_is_off_reaches_the_open_sheet() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/push", crate::fixtures::push::PUSH_OFF);
        let mut rt = settings(&fake);
        reach(&mut rt, "settings-notifications");
        click(&mut rt, "settings-notifications");
        let newest = read(&mut rt, |st| st.settings_read);
        let mut push: Push = serde_json::from_str(crate::fixtures::push::PUSH_OFF).unwrap();
        push.app_off = Some("Push to the app is off: set apns_topic in [console]".to_owned());
        rt.update(|st, _| land_read(st, newest, KEPT, None, None, Some(push)));
        rt.frame(1.0 / 60.0);
        assert!(
            texts(&rt).contains(&"Push to the app is off: set apns_topic in [console]".to_owned())
        );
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
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
        );
        assert!(has(&rt, "settings") && has(&rt, "home"));
        compare(&mut rt, "settings-mac");
    }

    /// From 900 points, what is drawn in each scrolled list sits in one column of at most
    /// `COLUMN` points, centred in its pane.
    #[test]
    fn a_wide_window_holds_settings_and_its_screens_in_a_centred_column() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, (1500.0, 900.0));
        rt.update(open_from_menu);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
        );
        rt.frame(1.0 / 60.0);
        let centred = |rt: &Runtime<State>, screen: &str, list: &str| {
            let all = rt.elements();
            let [px, _, pw, _] = rect(rt, screen);
            let middle = px + pw / 2.0;
            let mut seen = 0;
            for e in &all {
                let mut up = e.parent;
                while up.is_some_and(|at| all[at].key.as_deref() != Some(list)) {
                    up = up.and_then(|at| all[at].parent);
                }
                if up.is_none() || (e.key.is_none() && e.text.is_none()) {
                    continue;
                }
                seen += 1;
                let [x, _, w, _] = e.rect;
                assert!(
                    x >= middle - 340.5 && x + w <= middle + 340.5,
                    "{screen}: {:?} {:?} at {:?}, middle {middle}",
                    e.key,
                    e.text,
                    e.rect
                );
            }
            assert!(seen > 0, "nothing in {list}");
        };
        centred(&rt, "settings", "settings-list");
        for (row, screen, list) in [
            ("settings-models", "section", "section-list"),
            (
                "settings-notifications",
                "notifications",
                "notifications-list",
            ),
            ("settings-backups", "section", "section-list"),
        ] {
            reach(&mut rt, row);
            click(&mut rt, row);
            centred(&rt, screen, list);
            click(&mut rt, "back");
        }
    }

    /// The column grows with the text as drawn: the system's largest size at the app's 200%
    /// is six times the theme's, twice where the kit's own scale stops.
    #[test]
    fn the_column_grows_with_the_text_past_the_kits_largest_scale() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, (4500.0, 900.0));
        rt.update(open_from_menu);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
        );
        rt.update(|st, _| st.text_size = 200);
        rt.set_system_text_scale(3.0);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        // Six times 680, less the section's padding.
        let width = rect(&rt, "settings-hidden")[2];
        assert!((width - 4048.0).abs() < 1.5, "{width}");
    }

    #[test]
    fn the_sections_are_in_order_and_what_you_see_stays_where_it_is_when_the_reads_land() {
        for size in [MAC, PHONE] {
            let fake = Arc::new(Fake::console());
            let mut rt = home(&fake, size);
            fake.hold_reads("/api/settings");
            rt.update(open_from_menu);
            rt.frame(1.0 / 60.0);
            rt.frame(1.0 / 60.0);
            let top = |rt: &Runtime<State>, words: &str| {
                rt.elements()
                    .iter()
                    .find(|e| e.text.as_deref() == Some(words))
                    .unwrap_or_else(|| panic!("no {words:?} in {:?}", texts(rt)))
                    .rect[1]
            };
            let before = top(&rt, "What you see");
            assert!(
                top(&rt, "Reading") > top(&rt, "Your picture"),
                "Reading is below"
            );
            fake.release_reads();
            settled(&mut rt);
            rt.frame(1.0 / 60.0);
            assert_eq!(top(&rt, "What you see"), before);
            let at = [
                "What you see",
                "How Yard runs",
                "The record",
                "Your devices",
                "Stopping things",
            ]
            .map(|words| top(&rt, words));
            assert!(at.is_sorted_by(|a, b| a < b), "{size:?}: {at:?}");
        }
    }

    #[test]
    fn a_failed_read_keeps_its_line_inside_its_own_section() {
        for (path, lines) in [
            (
                "/api/settings",
                &[("How Yard runs", "Could not read the settings")][..],
            ),
            (
                "/api/system",
                &[
                    ("The record", "Could not read the record"),
                    ("Your devices", "Could not read your passkeys"),
                ][..],
            ),
        ] {
            let fake = Arc::new(Fake::console());
            fake.fail_reads(path, Some(500));
            let mut rt = settings(&fake);
            settled(&mut rt);
            rt.frame(1.0 / 60.0);
            for (section, words) in lines {
                let [_, top, _, tall] = rect(&rt, section);
                let line = rt
                    .elements()
                    .iter()
                    .find(|e| e.text.as_deref() == Some(*words))
                    .unwrap_or_else(|| panic!("no {words:?} in {:?}", texts(&rt)))
                    .rect;
                assert!(
                    line[1] >= top && line[1] + line[3] <= top + tall,
                    "{words:?} at {line:?} is outside {section:?}, {top} + {tall}"
                );
            }
        }
    }

    #[test]
    fn settings_at_the_largest_text_on_a_narrow_phone_clips_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, (320.0, 568.0));
        rt.update(open_from_menu);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
        );
        // An iPhone, not a Mac's narrow window: no extra draw at the Mac's first step.
        rt.update(|st, _| st.device.phone = true);
        crate::access_tests::check(&mut rt, "settings-narrow");
        // And at the app's own largest step on top of it.
        rt.update(|st, _| st.text_size = 200);
        crate::access_tests::check(&mut rt, "settings-narrow-200");
        rt.update(|st, _| st.text_size = 100);
        for (kind, name) in [
            (Kind::Models, "models-narrow"),
            (Kind::Limits, "limits-narrow"),
        ] {
            rt.update(move |st, _| section::open(st, kind));
            crate::access_tests::check(&mut rt, name);
            // And with a row opened, which draws the why and the buttons.
            let key = match kind {
                Kind::Models => "roles.surveyor.model",
                _ => "console.file_max_bytes",
            };
            open_row(&mut rt, key);
            crate::access_tests::check(&mut rt, &format!("{name}-opened"));
            rt.update(|st, _| st.text_size = 200);
            crate::access_tests::check(&mut rt, &format!("{name}-200"));
            rt.update(|st, _| st.text_size = 100);
            click(&mut rt, "back");
        }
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

    /// Limits and timeouts, with the row of `jobs.job_timeout_secs` opened.
    fn pass_errors(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = settings(fake);
        click(&mut rt, "settings-limits");
        open_row(&mut rt, "jobs.job_timeout_secs");
        rt
    }

    /// Opens the row of `key` by its name.
    fn open_row(rt: &mut Runtime<State>, key: &str) {
        reach(rt, &format!("setting-{key}"));
        click(rt, &format!("setting-{key}"));
        assert!(has(rt, &format!("setting-why-{key}")), "{key} opened");
    }

    /// Fills the field `control` of the row of `key`.
    fn fill_row(rt: &mut Runtime<State>, control: &str, key: &str, words: &str) {
        reach(rt, &format!("{control}-{key}"));
        fill(rt, &format!("{control}-{key}"), words);
    }

    fn press_row(rt: &mut Runtime<State>, control: &str, key: &str) {
        reach(rt, &format!("{control}-{key}"));
        click(rt, &format!("{control}-{key}"));
    }

    /// What the row of `key` holds: its text and who set the value read.
    fn row_holds(
        rt: &mut Runtime<State>,
        key: &str,
    ) -> (String, serde_json::Value, Option<String>) {
        read(rt, |st| match st.top() {
            Screen::Section(s) => {
                let row = s.held(key).expect("a row");
                (
                    row.value.text.clone(),
                    row.op.value.clone(),
                    row.op.set_by.clone(),
                )
            }
            _ => unreachable!("still on the section"),
        })
    }

    #[test]
    fn an_operating_setting_is_set_and_cleared_on_its_row() {
        let fake = Arc::new(Fake::console());
        let mut rt = pass_errors(&fake);
        let shown = texts(&rt);
        assert!(
            shown.contains(&"60 to 86400".to_owned()),
            "the bound under a number: {shown:?}"
        );
        compare(&mut rt, "setting-phone");
        fill_row(&mut rt, "setting-value", "jobs.job_timeout_secs", "90");
        fill_row(&mut rt, "setting-why", "jobs.job_timeout_secs", "calmer");
        press_row(&mut rt, "setting-set", "jobs.job_timeout_secs");
        settled(&mut rt);
        open_row(&mut rt, "jobs.job_timeout_secs");
        fill_row(
            &mut rt,
            "setting-why",
            "jobs.job_timeout_secs",
            "back to normal",
        );
        press_row(&mut rt, "setting-clear", "jobs.job_timeout_secs");
        settled(&mut rt);
        let url = format!("{KEPT}/api/settings");
        assert_eq!(
            sent(&fake),
            [
                (
                    url.clone(),
                    json!({"key": "jobs.job_timeout_secs", "value": 90, "why": "calmer"})
                ),
                (
                    url,
                    json!({"key": "jobs.job_timeout_secs", "clear": true, "why": "back to normal"})
                ),
            ]
        );
    }

    /// Opens Stop a lane and waits for the tickets it offers.
    fn stop_lane(rt: &mut Runtime<State>) {
        reach(rt, "settings-stop-lane");
        click(rt, "settings-stop-lane");
        settled(rt);
    }

    #[test]
    fn stop_lane_empty_reason_draws_question() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        stop_lane(&mut rt);
        let drawing = crate::ui_tests::drawing(&mut rt);
        assert!(
            drawing.contains("\"Why are you stopping it?\" "),
            "the empty reason must draw its question: {drawing}"
        );
    }

    #[test]
    fn selecting_role_clears_pick_validation() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        reach(&mut rt, "settings-restart-role");
        click(&mut rt, "settings-restart-role");
        click(&mut rt, "act-confirm");
        assert!(texts(&rt).contains(&"Pick one first".to_owned()));
        click(&mut rt, "pick-design");
        assert!(
            !texts(&rt).contains(&"Pick one first".to_owned()),
            "validation remains after picking a role"
        );
    }

    #[test]
    fn the_stopping_controls_send_nothing_until_confirm() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);

        reach(&mut rt, "settings-restart-role");
        click(&mut rt, "settings-restart-role");
        assert!(fake.written().is_empty(), "the row only opens the sheet");
        click(&mut rt, "act-confirm");
        assert!(fake.written().is_empty(), "no role picked");
        click(&mut rt, "pick-design");
        assert!(fake.written().is_empty(), "a pick sends nothing");
        click(&mut rt, "act-confirm");
        settled(&mut rt);
        assert!(texts(&rt).contains(&"Done".to_owned()));
        click(&mut rt, "pick-design");
        assert!(
            texts(&rt).contains(&"Done".to_owned()),
            "a sent action stays reported"
        );
        click(&mut rt, "back");

        stop_lane(&mut rt);
        click(&mut rt, "act-confirm");
        assert!(texts(&rt).contains(&"Pick one first".to_owned()));
        click(&mut rt, "pick-t-41");
        assert!(!texts(&rt).contains(&"Pick one first".to_owned()));
        click(&mut rt, "act-confirm");
        assert!(texts(&rt).contains(&"Say why you are stopping it".to_owned()));
        click(&mut rt, "pick-t-41");
        assert!(texts(&rt).contains(&"Say why you are stopping it".to_owned()));
        fill(&mut rt, "act-why", "wrong plan");
        compare(&mut rt, "stop-lane-phone");
        click(&mut rt, "act-confirm");
        settled(&mut rt);
        click(&mut rt, "back");

        reach(&mut rt, "settings-restart-workers");
        click(&mut rt, "settings-restart-workers");
        assert_eq!(
            fake.written().len(),
            2,
            "the sheet opens; nothing more is sent"
        );
        click(&mut rt, "act-confirm");
        settled(&mut rt);

        let action = |a: &str| format!("{KEPT}/api/actions/{a}");
        assert_eq!(
            sent(&fake),
            [
                (action("restart-role"), json!({"role": "design"})),
                (
                    action("stop-lane"),
                    json!({"ticket": "t-41", "why": "wrong plan"})
                ),
                (action("restart-workers"), json!({})),
            ]
        );
    }

    #[test]
    fn each_stopping_write_takes_a_one_use_challenge_for_that_very_request() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        reach(&mut rt, "settings-restart-workers");
        click(&mut rt, "settings-restart-workers");
        click(&mut rt, "act-confirm");
        settled(&mut rt);
        // The console asked for a challenge bound to the path and the body as sent.
        assert_eq!(
            fake.challenged(),
            [("/api/actions/restart-workers".to_owned(), "{}".to_owned())]
        );
        assert_eq!(
            fake.written().len(),
            1,
            "the write went out once the challenge was held"
        );
        assert!(texts(&rt).contains(&"Done".to_owned()));
    }

    #[test]
    fn a_console_that_wants_the_passkey_is_given_it_and_takes_the_write() {
        let fake = Arc::new(Fake::console());
        fake.require_assertion();
        let passkey = Arc::new(crate::fixtures::Passkeys::signing());
        let mut rt = settings(&fake);
        rt.update({
            let passkey = passkey.clone();
            move |st, _| st.passkey = passkey
        });
        reach(&mut rt, "settings-restart-workers");
        click(&mut rt, "settings-restart-workers");
        click(&mut rt, "act-confirm");
        settled(&mut rt);
        assert_eq!(
            passkey.asked(),
            ["c-1"],
            "the device signed the console's challenge"
        );
        assert_eq!(
            fake.written().len(),
            1,
            "the write went out with the assertion"
        );
        assert!(
            fake.heads()[0].iter().any(|(n, _)| n == "X-Yard-Assertion"),
            "{:?}",
            fake.heads()
        );
        assert!(texts(&rt).contains(&"Done".to_owned()), "{:?}", texts(&rt));
    }

    #[test]
    fn a_passkey_the_owner_closes_sends_no_stopping_write_and_says_so() {
        let fake = Arc::new(Fake::console());
        fake.require_assertion();
        let mut rt = settings(&fake);
        rt.update(|st, _| st.passkey = Arc::new(crate::fixtures::Passkeys::cancelling()));
        reach(&mut rt, "settings-restart-workers");
        click(&mut rt, "settings-restart-workers");
        click(&mut rt, "act-confirm");
        settled(&mut rt);
        assert!(
            fake.written().is_empty(),
            "nothing is sent without the assertion"
        );
        assert!(
            texts(&rt)
                .iter()
                .any(|t| t.contains("passkey was not given")),
            "{:?}",
            texts(&rt)
        );
        click(&mut rt, "back");
        reach(&mut rt, "settings-restart-role");
        click(&mut rt, "settings-restart-role");
        click(&mut rt, "pick-design");
        click(&mut rt, "act-confirm");
        settled(&mut rt);
        let refusal = texts(&rt)
            .into_iter()
            .find(|t| t.contains("passkey was not given"))
            .expect("refusal shown");
        click(&mut rt, "pick-design");
        assert!(texts(&rt).contains(&refusal), "a refusal stays reported");
    }

    #[test]
    fn stop_a_lane_offers_every_ticket_in_flight_and_no_other() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        stop_lane(&mut rt);
        // t-52 holds a claim and has no job running, so System's running list lacks it; t-49 is
        // parked and t-39 is done, which a stop refuses.
        for ticket in ["t-41", "t-44", "t-47", "t-52"] {
            assert!(has(&rt, &format!("pick-{ticket}")), "{ticket}");
        }
        for ticket in ["t-49", "t-38", "t-55", "t-39"] {
            assert!(!has(&rt, &format!("pick-{ticket}")), "{ticket}");
        }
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
            [
                (url.clone(), json!({"label": "work laptop"})),
                (url, json!({"remove": true}))
            ]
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
        assert!(
            !texts(&rt)
                .iter()
                .any(|t| t.contains("Other devices may need Yard opened"))
        );
    }

    #[test]
    fn not_what_i_said_asks_before_it_takes_an_answer_back() {
        let fake = Arc::new(Fake::console());
        // After the write the console reports the answer taken back.
        let mut after: Value = serde_json::from_str(crate::fixtures::system::SYSTEM).unwrap();
        after["recorded_answers"][0]["state"] = json!("retracted");
        fake.after_write(
            "POST /api/decisions/D-131-1/retract",
            "/api/system",
            after.to_string(),
        );
        let mut rt = settings(&fake);
        reach(&mut rt, "settings-answers");
        click(&mut rt, "settings-answers");
        settled(&mut rt);
        assert!(
            !has(&rt, "confirm-D-P412-1-no"),
            "a retracted answer has no button"
        );
        click(&mut rt, "confirm-D-131-1-no");
        assert!(fake.written().is_empty(), "the first press only asks");
        assert!(has(&rt, "confirm-send-D-131-1"));
        compare(&mut rt, "section-answers-confirm-phone");
        click(&mut rt, "confirm-cancel-D-131-1");
        assert!(!has(&rt, "confirm-send-D-131-1") && fake.written().is_empty());
        click(&mut rt, "confirm-D-131-1-no");
        click(&mut rt, "confirm-send-D-131-1");
        settled(&mut rt);
        assert_eq!(
            sent(&fake),
            [(format!("{KEPT}/api/decisions/D-131-1/retract"), json!({}))]
        );
        // The outcome: the read after the write draws the card with its "Not what I said" tag
        // and no button, no second press and no error.
        assert!(!has(&rt, "confirm-send-D-131-1") && !has(&rt, "confirm-error"));
        assert!(
            !has(&rt, "confirm-D-131-1-no"),
            "a retracted answer has no button"
        );
        assert!(
            texts(&rt).contains(&"Not what I said".to_owned()),
            "{:?}",
            texts(&rt)
        );
    }

    #[test]
    fn operating_rows_show_readable_values_and_keep_their_editors() {
        let fake = Arc::new(Fake::console());
        let mut data: Value = serde_json::from_str(crate::fixtures::settings::SETTINGS).unwrap();
        data["operating"][0]["value"] = json!(["fiber/codex/gpt-6.1-terra", "unknown-model"]);
        fake.serve("/api/settings", data.to_string());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-models");
        let shown = texts(&rt);
        assert!(
            shown.contains(&"GPT-6.1 Terra, then unknown-model".to_owned()),
            "{shown:?}"
        );
        assert!(
            shown
                .iter()
                .any(|s| s.starts_with("Default Claude Sonnet 5.5. Set by")),
            "{shown:?}"
        );
        assert!(
            shown.iter().all(|s| !s.contains('[') && !s.contains('"')),
            "{shown:?}"
        );
        assert!(
            !shown.iter().any(|s| s == "Default Gemini 4 Pro"),
            "{shown:?}"
        );
        let item = crate::ui_tests::element(&rt, "setting-models.fix").unwrap();
        assert_eq!(item.label.as_deref(), Some("models.fix"));
        click(&mut rt, "setting-models.fix");
        assert!(has(&rt, "setting"));
    }

    #[test]
    fn each_section_draws_what_the_reads_gave() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        for (row, name, words) in [
            ("settings-models", "section-models-phone", "Fix"),
            (
                "settings-limits",
                "section-limits-phone",
                "job_timeout_secs",
            ),
            (
                "settings-files",
                "section-files-phone",
                "240 MB of 4.7 GB used",
            ),
            (
                "settings-answers",
                "section-answers-phone",
                "Not what I said",
            ),
            ("settings-backups", "section-backups-phone", "Copies go to"),
        ] {
            reach(&mut rt, row);
            click(&mut rt, row);
            assert!(
                texts(&rt).iter().any(|t| t.contains(words)),
                "{row} shows {words}: {:?}",
                texts(&rt)
            );
            compare(&mut rt, name);
            click(&mut rt, "back");
        }
        let mut mac = home(&fake, MAC);
        mac.update(open_from_menu);
        until(
            &mut mac,
            |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
        );
        for (row, drawing) in [
            ("settings-models", "section-models-mac"),
            ("settings-limits", "section-limits-mac"),
        ] {
            reach(&mut mac, row);
            click(&mut mac, row);
            compare(&mut mac, drawing);
            click(&mut mac, "back");
        }
    }

    /// The ink of the first text showing `words`.
    fn ink_of(rt: &Runtime<State>, words: &str) -> rune::Color {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.text.as_deref() == Some(words))
            .unwrap_or_else(|| panic!("no {words:?} in {:?}", texts(rt)))
            .text_color
            .expect("text has an ink")
    }

    #[test]
    fn a_failed_nightly_push_is_drawn_as_bad_on_the_row_and_its_screen() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/system", crate::fixtures::system::TROUBLE);
        let read: Value = serde_json::from_str(crate::fixtures::system::TROUBLE).unwrap();
        let (last, at) = (
            read["backup"]["last_at"].as_i64().unwrap(),
            read["backup"]["nightly_at"].as_i64().unwrap(),
        );
        let mut rt = settings(&fake);
        // "Stop a lane" is drawn in the bad colour.
        reach(&mut rt, "settings-stop-lane");
        let bad = ink_of(&rt, "Stop a lane");
        reach(&mut rt, "settings-backups");
        let row = format!("Last {} · nightly push failed", super::super::when(last));
        assert_eq!(ink_of(&rt, &row), bad, "the row's failed push is bad");
        click(&mut rt, "settings-backups");
        let push = format!(
            "Nightly push failed, last worked {}",
            super::super::when(at)
        );
        assert_eq!(ink_of(&rt, &push), bad, "the screen's push line is bad");
        assert_ne!(ink_of(&rt, "Copies go to second disk"), bad);
    }

    #[test]
    fn a_nightly_push_that_worked_is_not_drawn_as_bad() {
        let fake = Arc::new(Fake::console());
        let read: Value = serde_json::from_str(crate::fixtures::system::SYSTEM).unwrap();
        let at = read["backup"]["nightly_at"].as_i64().unwrap();
        let mut rt = settings(&fake);
        reach(&mut rt, "settings-backups");
        click(&mut rt, "settings-backups");
        let push = format!("Nightly push {}", super::super::when(at));
        assert_eq!(ink_of(&rt, &push), ink_of(&rt, "Copies go to second disk"));
    }

    #[test]
    fn a_passkey_screen_draws_its_name_rename_and_remove() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-passkey-2");
        for key in ["passkey-label", "passkey-rename", "passkey-remove"] {
            assert!(has(&rt, key), "{key}");
        }
        compare(&mut rt, "passkey-phone");
    }

    /// The settings read with `key` given `set_by` and `value`.
    pub(crate) fn with(key: &str, value: Value, set_by: Value) -> String {
        let mut read: Value = serde_json::from_str(crate::fixtures::settings::SETTINGS).unwrap();
        let op = read["operating"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|o| o["key"] == key)
            .unwrap();
        op["value"] = value;
        op["set_by"] = set_by;
        read.to_string()
    }

    #[test]
    fn a_row_follows_the_read_after_a_set_and_after_a_clear() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-limits");
        // A setting nobody has set has no "Use the default".
        open_row(&mut rt, "waits.ci_minutes");
        assert!(!has(&rt, "setting-clear-waits.ci_minutes"));
        fake.after_write(
            "POST /api/settings",
            "/api/settings",
            with("waits.ci_minutes", json!(45), json!("owner")),
        );
        fill_row(&mut rt, "setting-value", "waits.ci_minutes", "45");
        fill_row(&mut rt, "setting-why", "waits.ci_minutes", "long builds");
        press_row(&mut rt, "setting-set", "waits.ci_minutes");
        settled(&mut rt);
        open_row(&mut rt, "waits.ci_minutes");
        assert!(
            has(&rt, "setting-clear-waits.ci_minutes"),
            "it is set now, so it can go back to the default"
        );
        // Clearing it: the row shows the file's value again and the button goes.
        fake.after_write(
            "POST /api/settings",
            "/api/settings",
            with("waits.ci_minutes", json!(30), Value::Null),
        );
        fill_row(&mut rt, "setting-why", "waits.ci_minutes", "back to normal");
        press_row(&mut rt, "setting-clear", "waits.ci_minutes");
        settled(&mut rt);
        let (value, _, set_by) = row_holds(&mut rt, "waits.ci_minutes");
        assert_eq!((value, set_by), ("30".to_owned(), None));
        open_row(&mut rt, "waits.ci_minutes");
        assert!(!has(&rt, "setting-clear-waits.ci_minutes"));
    }

    #[test]
    fn a_read_that_lands_leaves_an_unsent_change_on_its_row() {
        let fake = Arc::new(Fake::console());
        let mut rt = pass_errors(&fake);
        fill_row(&mut rt, "setting-value", "jobs.job_timeout_secs", "90");
        fake.serve(
            "/api/settings",
            with("jobs.job_timeout_secs", json!(120), json!("owner")),
        );
        rt.update(|st, _| load(st));
        settled(&mut rt);
        let (value, read, _) = row_holds(&mut rt, "jobs.job_timeout_secs");
        assert_eq!((value.as_str(), read), ("90", json!(120)));
        // Typed back to what it first held, it still differs from the value now in force, so
        // another row is not changed over it.
        fill_row(&mut rt, "setting-value", "jobs.job_timeout_secs", "7200");
        reach(&mut rt, "setting-more-limits.git_timeout_secs");
        click(&mut rt, "setting-more-limits.git_timeout_secs");
        assert!(has(&rt, "setting-blocked-limits.git_timeout_secs"));
        assert_eq!(row_holds(&mut rt, "jobs.job_timeout_secs").0, "7200");
        // Cancel goes back to what was read since.
        press_row(&mut rt, "setting-cancel", "jobs.job_timeout_secs");
        assert_eq!(row_holds(&mut rt, "jobs.job_timeout_secs").0, "120");
    }

    #[test]
    fn a_read_that_is_not_the_newest_or_is_for_another_address_changes_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        let before = read(&mut rt, |st| super::last(st).0.unwrap().files.used_bytes);
        let mut older: Read =
            serde_json::from_str(&with("jobs.job_timeout_secs", json!(9000), json!("owner")))
                .unwrap();
        older.files.used_bytes = 1;
        let newest = read(&mut rt, |st| st.settings_read);
        // An older read of Settings ends after the newest.
        rt.update(|st, _| land_read(st, newest - 1, KEPT, Some(older.clone()), None, None));
        assert_eq!(
            read(&mut rt, |st| super::last(st).0.unwrap().files.used_bytes),
            before
        );
        // One made for the address before the owner changed it.
        rt.update(|st, _| {
            land_read(
                st,
                newest,
                "https://old.example.ts.net",
                Some(older.clone()),
                None,
                None,
            )
        });
        assert_eq!(
            read(&mut rt, |st| super::last(st).0.unwrap().files.used_bytes),
            before
        );
        // The newest, for the kept address, lands.
        rt.update(|st, _| land_read(st, newest, KEPT, Some(older.clone()), None, None));
        assert_eq!(
            read(&mut rt, |st| super::last(st).0.unwrap().files.used_bytes),
            1
        );
    }

    #[test]
    fn a_write_that_ends_after_back_does_not_land_on_the_screen_opened_next() {
        let fake = Arc::new(Fake::console());
        let mut rt = pass_errors(&fake);
        fill_row(&mut rt, "setting-value", "jobs.job_timeout_secs", "90");
        fill_row(&mut rt, "setting-why", "jobs.job_timeout_secs", "calmer");
        fake.hold_writes();
        press_row(&mut rt, "setting-set", "jobs.job_timeout_secs");
        let busy = read(
            &mut rt,
            |st| matches!(st.top(), Screen::Section(s) if s.busy()),
        );
        assert!(busy, "the write is out and unanswered");
        // Back, and the page opens again while that write is still out.
        click(&mut rt, "back");
        click(&mut rt, "settings-limits");
        open_row(&mut rt, "waits.ci_minutes");
        fake.release_writes();
        until(&mut rt, |st| {
            !fake.written().is_empty() && st.settings_landed == st.settings_read
        });
        let other = read(&mut rt, |st| match st.top() {
            Screen::Section(s) => s
                .held("waits.ci_minutes")
                .map(|s| (s.busy, s.line.clone(), s.refused.clone())),
            _ => None,
        });
        assert_eq!(other, Some((false, None, None)));
    }

    #[test]
    fn a_passkey_and_a_stop_that_end_after_back_do_not_land_on_the_next_screen() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-passkey-2");
        fake.hold_writes();
        click(&mut rt, "passkey-rename");
        click(&mut rt, "back");
        click(&mut rt, "settings-passkey-1");
        reach(&mut rt, "settings-passkey-1");
        fake.release_writes();
        until(&mut rt, |st| {
            !fake.written().is_empty() && st.settings_landed == st.settings_read
        });
        let other = read(&mut rt, |st| match st.top() {
            Screen::Passkey(p) => Some((p.id, p.busy, p.line.clone())),
            _ => None,
        });
        assert_eq!(other, Some((1, false, None)));

        click(&mut rt, "back");
        reach(&mut rt, "settings-restart-workers");
        click(&mut rt, "settings-restart-workers");
        fake.hold_writes();
        click(&mut rt, "act-confirm");
        click(&mut rt, "back");
        reach(&mut rt, "settings-restart-role");
        click(&mut rt, "settings-restart-role");
        fake.release_writes();
        until(&mut rt, |st| {
            fake.written().len() == 2 && st.settings_landed == st.settings_read
        });
        let other = read(&mut rt, |st| match st.top() {
            Screen::Act(a) => Some((a.which, a.busy, a.line.clone())),
            _ => None,
        });
        assert_eq!(other, Some((Stopping::Role, false, None)));
    }

    #[test]
    fn the_bottom_bar_is_on_settings_and_the_screens_opened_from_it_and_on_a_channel() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        let bar = |rt: &Runtime<State>| {
            [
                "home-bar",
                "bar-home",
                "bar-recent",
                "bar-tickets",
                "bar-search",
            ]
            .map(|k| has(rt, k))
        };
        assert_eq!(bar(&rt), [true; 5], "Settings itself");
        for row in [
            "settings-models",
            "settings-restart-workers",
            "settings-passkey-2",
        ] {
            reach(&mut rt, row);
            click(&mut rt, row);
            assert_eq!(bar(&rt), [true; 5], "{row}");
            click(&mut rt, "back");
        }
        // Home goes back to the lists, and the bar is on a channel and a thread.
        click(&mut rt, "bar-home");
        assert!(has(&rt, "home"));
        click(&mut rt, "channel-general");
        assert!(has(&rt, "channel"));
        assert_eq!(bar(&rt), [true; 5], "a channel");
        // Inbox leaves the thread for Inbox, Tickets for its list.
        for tab in ["bar-recent", "bar-tickets"] {
            rt.update(|st, _| super::super::thread::open(st, KEPT.into(), 10, "Opened".into()));
            until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
            assert_eq!(bar(&rt), [true; 5], "a thread");
            click(&mut rt, tab);
            let opened = match rt.state.top() {
                Screen::Recent(_) => tab == "bar-recent",
                Screen::Tickets(_) => tab == "bar-tickets",
                _ => false,
            };
            assert!(opened, "{tab}");
            assert_eq!(read(&mut rt, State::depth), 2, "{tab}");
        }
        // The address field has none: there is no console yet to go to.
        let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
        assert!(has(&rt, "address") && !has(&rt, "home-bar"));
        let _ = &mut rt;
    }

    #[test]
    fn the_bar_floats_over_settings_and_a_thread_set_in_from_the_sides() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        let check = |rt: &Runtime<State>, screen: &str| {
            let bar = crate::ui_tests::rect(rt, "home-bar");
            let page = crate::ui_tests::rect(rt, screen);
            // The screen's area is the whole window and the bar is over it, not beside it.
            let area = crate::ui_tests::rect(rt, "screen-area");
            assert_eq!((area[1], area[3]), (0.0, PHONE.1), "{screen} {area:?}");
            // Pinned to the window's foot, and the page keeps clear of it.
            assert!((bar[1] + bar[3] - PHONE.1).abs() < 0.5, "{screen} {bar:?}");
            assert!(
                page[1] + page[3] <= bar[1] + 0.5,
                "{screen} runs under the bar: {page:?} {bar:?}"
            );
            // The panel is its own rounded box 12 points in from each side.
            let panel = crate::ui_tests::rect(rt, "bar-home");
            assert!(
                panel[0] >= 12.0 && panel[0] + panel[2] <= PHONE.0 - 12.0,
                "{screen} {panel:?}"
            );
        };
        check(&rt, "settings");
        rt.update(|st, _| super::super::thread::open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
        check(&rt, "thread");
        // What the thread holds at its foot, its reply box, ends above the bar.
        let bar = crate::ui_tests::rect(&rt, "home-bar");
        let reply = crate::ui_tests::rect(&rt, "reply");
        assert!(reply[1] + reply[3] <= bar[1] + 0.5, "{reply:?} {bar:?}");
    }

    const NOT_SENT: &str = "Not sent: sign in to Yard first";

    /// A console that wants a session, and the passkey that gives one.
    fn signed_out() -> (Arc<Fake>, Arc<crate::fixtures::Passkeys>) {
        let fake = Arc::new(Fake::console());
        fake.answer_auth(
            "/auth/login/options",
            200,
            r#"{"publicKey":{"challenge":"c-login","rpId":"yard.example.ts.net"}}"#,
        );
        fake.answer_auth(
            "/auth/login",
            200,
            r#"{"ok":true,"text":"Signed in with phone","token":"tok-1","expires_at":1}"#,
        );
        fake.require_session("tok-1");
        (fake, Arc::new(crate::fixtures::Passkeys::signing()))
    }

    fn with_passkey(rt: &mut Runtime<State>, passkey: &Arc<crate::fixtures::Passkeys>) {
        let passkey = Arc::clone(passkey);
        rt.update(move |st, _| st.passkey = passkey);
    }

    /// The writes sent under `/api/`, refused ones included, as `(url, body)`.
    fn api_writes(fake: &Fake) -> Vec<(String, Value)> {
        sent(fake)
            .into_iter()
            .filter(|(url, _)| url.contains("/api/"))
            .collect()
    }

    fn sheet_open(rt: &mut Runtime<State>) {
        until(rt, |st| st.signin.open);
    }

    #[test]
    fn a_setting_refused_for_want_of_a_session_signs_in_and_is_sent_once_more() {
        let (fake, passkey) = signed_out();
        let mut rt = pass_errors(&fake);
        with_passkey(&mut rt, &passkey);
        fill_row(&mut rt, "setting-value", "jobs.job_timeout_secs", "90");
        fill_row(&mut rt, "setting-why", "jobs.job_timeout_secs", "calmer");
        press_row(&mut rt, "setting-set", "jobs.job_timeout_secs");
        sheet_open(&mut rt);
        assert_eq!(api_writes(&fake).len(), 1, "the refused write");
        click(&mut rt, "signin-go");
        until(&mut rt, |st| !st.signin.open);
        settled(&mut rt);
        let write = (
            format!("{KEPT}/api/settings"),
            json!({"key": "jobs.job_timeout_secs", "value": 90, "why": "calmer"}),
        );
        assert_eq!(
            api_writes(&fake),
            [write.clone(), write],
            "the refused write, then the same one once more after sign-in"
        );
        assert!(
            fake.heads()
                .last()
                .unwrap()
                .contains(&("Authorization".into(), "Bearer tok-1".into()))
        );
        assert!(texts(&rt).contains(&"Done".to_owned()), "{:?}", texts(&rt));
        assert!(
            has(&rt, "setting-jobs.job_timeout_secs"),
            "the owner is still on the page"
        );
    }

    #[test]
    fn a_stopping_write_refused_for_want_of_a_session_signs_in_and_is_sent_once_more() {
        let (fake, passkey) = signed_out();
        let mut rt = settings(&fake);
        with_passkey(&mut rt, &passkey);
        reach(&mut rt, "settings-restart-workers");
        click(&mut rt, "settings-restart-workers");
        click(&mut rt, "act-confirm");
        sheet_open(&mut rt);
        click(&mut rt, "signin-go");
        until(&mut rt, |st| !st.signin.open);
        settled(&mut rt);
        let write = (format!("{KEPT}/api/actions/restart-workers"), json!({}));
        assert_eq!(
            api_writes(&fake),
            [write.clone(), write],
            "refused, then sent once more"
        );
        assert!(
            fake.heads()
                .last()
                .unwrap()
                .contains(&("Authorization".into(), "Bearer tok-1".into()))
        );
        assert!(texts(&rt).contains(&"Done".to_owned()), "{:?}", texts(&rt));
        assert!(has(&rt, "act"));
    }

    #[test]
    fn a_passkey_write_and_a_retraction_open_the_sheet_too() {
        let (fake, passkey) = signed_out();
        let mut rt = settings(&fake);
        with_passkey(&mut rt, &passkey);
        click(&mut rt, "settings-passkey-2");
        click(&mut rt, "passkey-rename");
        sheet_open(&mut rt);
        click(&mut rt, "signin-cancel");
        until(&mut rt, |st| !st.signin.open);
        settled(&mut rt);
        assert!(texts(&rt).contains(&NOT_SENT.to_owned()));
        click(&mut rt, "back");
        reach(&mut rt, "settings-answers");
        click(&mut rt, "settings-answers");
        settled(&mut rt);
        click(&mut rt, "confirm-D-131-1-no");
        click(&mut rt, "confirm-send-D-131-1");
        sheet_open(&mut rt);
    }

    #[test]
    fn cancelling_the_sheet_does_not_send_again_and_says_not_sent() {
        let (fake, passkey) = signed_out();
        let mut rt = pass_errors(&fake);
        with_passkey(&mut rt, &passkey);
        fill_row(&mut rt, "setting-value", "jobs.job_timeout_secs", "90");
        fill_row(&mut rt, "setting-why", "jobs.job_timeout_secs", "calmer");
        press_row(&mut rt, "setting-set", "jobs.job_timeout_secs");
        sheet_open(&mut rt);
        click(&mut rt, "signin-cancel");
        until(&mut rt, |st| !st.signin.open);
        settled(&mut rt);
        assert_eq!(
            api_writes(&fake).len(),
            1,
            "only the refused write; no second try"
        );
        assert!(
            texts(&rt).contains(&NOT_SENT.to_owned()),
            "{:?}",
            texts(&rt)
        );
        let busy = read(
            &mut rt,
            |st| matches!(st.top(), Screen::Section(s) if s.busy()),
        );
        assert!(!busy, "the field is writable again");
    }

    #[test]
    fn a_passkey_with_no_recorded_kind_still_has_its_row() {
        let fake = Arc::new(Fake::console());
        let mut system: Value = serde_json::from_str(crate::fixtures::system::SYSTEM).unwrap();
        for p in system["passkeys"].as_array_mut().unwrap() {
            p["kind"] = json!("unknown");
        }
        fake.serve("/api/system", system.to_string());
        let mut rt = settings(&fake);
        for id in [1, 2] {
            assert!(has(&rt, &format!("settings-passkey-{id}")), "passkey {id}");
        }
        click(&mut rt, "settings-passkey-2");
        assert!(has(&rt, "passkey-rename") && has(&rt, "passkey-remove"));
    }

    #[test]
    fn the_menu_brings_settings_to_the_front_over_an_open_thread() {
        let fake = Arc::new(Fake::console());
        // Under 900 the thread is the one screen shown, from 900 to 1100 it covers the main
        // column, and from 1100 it sits in the rail.
        for size in [PHONE, (800.0, 720.0), (1000.0, 720.0), MAC] {
            let mut rt = home(&fake, size);
            rt.update(|st, _| super::super::thread::open(st, KEPT.into(), 10, "Opened".into()));
            until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
            rt.update(open_from_menu);
            until(&mut rt, |st| {
                st.open()
                    .any(|s| matches!(s, Screen::Settings(s) if s.read.is_some()))
            });
            assert!(has(&rt, "settings") && !has(&rt, "thread"), "{size:?}");
            // Settings opens over the window: the thread stays open (app.md, On the Mac).
            assert!(
                crate::ui_tests::read(&mut rt, |st| st
                    .open()
                    .any(|s| matches!(s, Screen::Thread(_)))),
                "{size:?}"
            );
        }
    }

    #[test]
    fn on_the_mac_settings_keeps_the_open_thread_and_another_place_brings_it_back() {
        let fake = Arc::new(Fake::console());
        // From the menu and from the left column's foot alike.
        for how in ["menu", "side-settings"] {
            let mut rt = home(&fake, MAC);
            rt.update(|st, _| super::super::thread::open(st, KEPT.into(), 10, "Opened".into()));
            until(
                &mut rt,
                |st| matches!(st.top(), Screen::Thread(t) if t.idle()),
            );
            assert!(has(&rt, "rail"));
            if how == "menu" {
                rt.update(open_from_menu);
            } else {
                click(&mut rt, how);
            }
            until(&mut rt, |st| {
                st.open()
                    .any(|s| matches!(s, Screen::Settings(s) if s.read.is_some()))
            });
            // Settings fills the main column; the thread is not drawn, but kept.
            assert!(has(&rt, "settings") && !has(&rt, "rail"), "{how}");
            assert!(read(
                &mut rt,
                |st| matches!(st.top(), Screen::Thread(t) if t.id == 10)
            ));
            // Picking another place closes the thread: it belongs to the place it was beside
            // (D-1004-1).
            rt.update(|st, _| crate::ui::recent::open_needs(st));
            rt.frame(1.0 / 60.0);
            assert!(!has(&rt, "rail") && !has(&rt, "settings"), "{how}");
            assert!(read(&mut rt, |st| !matches!(st.top(), Screen::Thread(_))));
        }
    }

    #[test]
    fn home_has_the_settings_gear_at_the_top_right_on_the_iphone_and_it_opens_settings() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        assert!(has(&rt, "home-settings"));
        let gear = crate::ui_tests::rect(&rt, "home-settings");
        let title = crate::ui_tests::rect(&rt, "home-title");
        assert!(
            gear[0] > PHONE.0 / 2.0 && gear[1] < 60.0,
            "top right: {gear:?}"
        );
        assert!(gear[0] > title[0], "{gear:?} {title:?}");
        // The control is the gear icon, not the word or a ⚙ character.
        crate::ui::icons::assert_glyph(&rt, "home-settings", "Settings");
        assert!(!crate::ui_tests::texts(&rt).iter().any(|t| t == "⚙"));
        click(&mut rt, "home-settings");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
        );
        assert!(has(&rt, "settings"));
        // From 900 the left column's foot has it instead.
        let rt = home(&fake, MAC);
        assert!(!has(&rt, "home-settings") && has(&rt, "side-settings"));
    }

    #[test]
    fn sizes_read_in_the_largest_whole_unit() {
        assert_eq!(size(251_658_240), "240 MB");
        assert_eq!(size(1 << 30), "1 GB");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(10), "10 bytes");
    }
}
