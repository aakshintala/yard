//! Settings (console-api.md Amendment (13)), reached from the bottom bar under 900 points
//! (Amendment 2026-12-08 (21)), from the left column from 900, and from "Settings…" in the Mac's
//! menu. It reads `GET /api/settings`, `GET /api/system` and `GET /api/push` and draws five
//! groups, each a heading over a box of rows (the text size is changed on its row, the others open
//! their screen), and a foot with the two versions and "Change address".

use crate::ui::Fit as _;

#[cfg(test)]
pub(super) mod tests;
use super::page_frame::column_width;
pub(super) use super::page_frame::{column, head, heading, note};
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
    super::skills_settings::load(st);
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
    done: impl Fn(&mut Screen, Result<String, WriteError>) + Clone + Send + 'static,
) {
    let id = *st.nav.top();
    dispatch(st, id, Arc::new(job), done, false);
}

fn dispatch(
    st: &mut State,
    id: u64,
    job: Job,
    done: impl Fn(&mut Screen, Result<String, WriteError>) + Clone + Send + 'static,
    again: bool,
) {
    let Some(origin) = st.kept() else {
        return land(st, id, done, Err(WriteError::NoAnswer));
    };
    let held = Arc::clone(&job);
    let landed = done.clone();
    let started = super::run(
        st,
        move |f| held(f, &origin),
        move |st, answer, _| match answer {
            Err(WriteError::SignIn) if !again => {
                let then: super::signin::Again = Box::new(move |st, signed| {
                    if signed {
                        dispatch(st, id, job, landed, true);
                    } else {
                        land(st, id, landed, Err(WriteError::SignIn));
                    }
                });
                super::signin::refused(st, then);
            }
            answer => {
                land(st, id, landed, answer);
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
    done: impl Fn(&mut Screen, Result<String, WriteError>) + Clone + Send + 'static,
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
        line("settings-skills".into(), "Skills", None, false, k)
            .on_press(super::skills_settings::open),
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
