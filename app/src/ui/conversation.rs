//! Shared conversations: complete message lists and composers mounted below a screen's header.
//! Channel/Direct and thread adapters retain their state, actions and platform keyboard hooks;
//! callers mount the whole conversation rather than rebuilding its rows or send controls.
//! The author layout and field/box primitives also serve the existing ticket comments.

mod host;
#[cfg(test)]
mod tests;

use super::model_pick;
use rune::{Align, El, TextEdit, col, el, row, text};
use rune_kit::{Kit, TextArea};

use super::{Device, home, image, mac_box, mark, phone_box};
use crate::client::machines::InThread;
use crate::client::nav::Nav;
use crate::client::thread::Post;

/// A complete message list and composer, including controls between them (such as find).
/// Keeping these together lets another screen host a conversation without drawing its own
/// messages or send controls. The screen owns only the header and outer navigation hooks.
pub(crate) struct Conversation {
    messages: El,
    controls: Option<El>,
    composer: El,
}

impl Conversation {
    pub(crate) fn new(messages: El, composer: El) -> Self {
        Self {
            messages,
            controls: None,
            composer,
        }
    }

    pub(crate) fn controls(mut self, controls: Option<El>) -> Self {
        self.controls = controls;
        self
    }

    pub(crate) fn channel(c: &super::channel::Channel, k: &Kit, device: &Device) -> Self {
        super::channel::conversation::conversation(c, k, device)
    }

    pub(crate) fn thread(t: &super::thread::Thread, k: &Kit, device: &Device) -> Self {
        super::thread::conversation(t, k, device)
    }

    /// Mount without an extra layout node: scroll identity, focus and keyboard avoidance
    /// remain those of the original list and platform composer.
    pub(crate) fn mount(self, shell: El) -> El {
        shell
            .child(self.messages)
            .children(self.controls)
            .child(self.composer)
    }
}

/// A clock time without a date, for places that supply their own date.
pub(crate) fn hm(at: i64) -> String {
    let time = super::local(at);
    format!("{:02}:{:02}", time.hour, time.minute)
}

/// A thread event is a centered line rather than a message from an author.
pub(crate) fn event(p: &Post, k: &Kit) -> El {
    col().key(format!("post-{}", p.id)).w_full().py(4.0).child(
        text(p.text.clone())
            .font(k.ty.small)
            .color(k.c.text_faint)
            .wrap()
            .w_full()
            .align(Align::Center),
    )
}

/// A post's picture, author, time and content. `first` is true for the first post under a day
/// line, which keeps the smaller space above its header.
#[allow(clippy::too_many_arguments)]
pub(crate) fn post(
    p: &Post,
    nav: Option<&Nav>,
    first: bool,
    extra: Option<El>,
    recipients: Option<String>,
    said: El,
    k: &Kit,
    now: i64,
) -> El {
    let mut out = row()
        .key(format!("post-{}", p.id))
        .w_full()
        .gap(10.0)
        .pt(if first { 10.0 } else { 16.0 });
    let picture = nav.and_then(|n| n.drawn(&p.sender));
    let drawn = mark::view(
        nav.and_then(|n| n.mark(&p.sender)),
        picture,
        &p.sender,
        28.0,
        false,
        k,
    );
    out = out.child(
        el().w(28.0)
            .child(image::face::button(drawn, &p.sender, picture, 28.0)),
    );
    let mut head = row()
        .gap(6.0)
        .center_y()
        .child(
            text(home::name(&p.sender))
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            text(crate::time::row(p.at, now, super::local))
                .font(k.ty.small)
                .color(k.c.text_faint),
        )
        .children(model_name(p, nav, k))
        .children(recipients.map(|words| recipient_text(words, k)))
        .flex_wrap();
    if let Some(extra) = extra {
        head = head.w_full().child(el().grow(1.0)).child(extra);
    }
    let main = col().grow(1.0).min_w(0.0).gap(2.0).child(head);
    out.child(main.child(said))
}

/// Recipient words shared by thread posts and channel entries.
pub(crate) fn recipients(
    for_names: &[String],
    fyi: &[String],
    direct: Option<&str>,
    owner_card: bool,
) -> Option<String> {
    if direct.is_some_and(|role| {
        for_names
            .iter()
            .chain(fyi)
            .all(|n| n == "owner" || n == role)
    }) {
        return None;
    }
    let label = |name: &str| match name {
        "owner" => "you".to_owned(),
        "all" => "everyone".to_owned(),
        _ => super::display_names::shown(name).unwrap_or_else(|| name.to_owned()),
    };
    let names: Vec<_> = for_names
        .iter()
        .filter(|n| !(owner_card && *n == "owner"))
        .map(|n| label(n))
        .collect();
    let informed: Vec<_> = fyi.iter().map(|n| label(n)).collect();
    let mut words = Vec::new();
    if !names.is_empty() {
        words.push(format!("to {}", names.join(", ")));
    }
    if !informed.is_empty() {
        words.push(format!("fyi {}", informed.join(", ")));
    }
    (!words.is_empty()).then(|| words.join(" · "))
}

pub(crate) fn recipient_text(words: String, k: &Kit) -> El {
    text(words)
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap_anywhere()
        .min_w(0.0)
        .shrink()
}

/// Words for one active job; pick-ups alone are already shown by the tick.
pub(crate) fn activity_line(a: &crate::client::thread::Activity, now: i64) -> Option<String> {
    let state = match a.state.as_str() {
        "working" => "is working",
        "queued" => "is waiting to start",
        _ => return None,
    };
    let minutes = now.saturating_sub(a.since).max(0) / 60_000;
    Some(format!("{} {state}, {minutes} min", home::name(&a.role)))
}

/// What a list row says is being done in its thread: the first role held up on its machine, else
/// the first active job.
pub(crate) fn row_activity(
    activity: &[crate::client::thread::Activity],
    machines: &[InThread],
    now: i64,
) -> Option<String> {
    machines
        .iter()
        .find_map(|m| Some(format!("{}: {}", home::name(&m.role), m.wait()?)))
        .or_else(|| activity.first().and_then(|a| activity_line(a, now)))
}

/// Quiet live work at the foot of either view of a thread, then each session's machines and the
/// machine now selected for each role.
pub(crate) fn activity(thread: &crate::client::thread::Thread, now: i64, k: &Kit) -> Option<El> {
    // A session held up on its machine is not "working": its own line below says what it is.
    let held = |role: &str| {
        thread
            .role_machines
            .iter()
            .any(|m| m.role == role && m.wait().is_some())
    };
    let working: Vec<_> = thread
        .activity
        .iter()
        .filter(|a| !held(&a.role))
        .filter_map(|a| activity_line(a, now))
        .collect();
    let machines = machine_lines(&thread.role_machines);
    let line = |words: String, key: &str| {
        text(words)
            .font(k.ty.small)
            .color(k.c.text_muted)
            .wrap()
            .key(key.to_owned())
    };
    (!working.is_empty() || !machines.is_empty()).then(|| {
        let mut out = col()
            .key("thread-activity-foot")
            .w_full()
            .pt(12.0)
            .gap(8.0)
            .child(el().w_full().h(1.0).fill(k.c.border_muted));
        if !working.is_empty() {
            out = out.child(line(working.join("\n"), "thread-working"));
        }
        if !machines.is_empty() {
            out = out.child(line(machines.join("\n"), "thread-machines"));
        }
        out
    })
}

/// Exceptional session routes, then saved selections that differ from the role default.
fn machine_lines(machines: &[InThread]) -> Vec<String> {
    let mut out: Vec<String> = machines
        .iter()
        .flat_map(|m| m.sessions.iter().map(|s| (&m.role, s)))
        .filter(|(_, s)| s.machines.needs_words())
        .map(|(role, s)| {
            format!(
                "{} A-{} · {}",
                home::name(role),
                s.activation,
                s.machines.status()
            )
        })
        .collect();
    let mut now: Vec<(String, Vec<String>)> = Vec::new();
    for m in machines {
        if m.saved_override.is_none() || m.saved_override == m.default_host {
            continue;
        }
        let (host, name) = (m.selected(), home::name(&m.role));
        match now.iter_mut().find(|(h, _)| *h == host) {
            Some((_, names)) => names.push(name),
            None => now.push((host, vec![name])),
        }
    }
    out.extend(
        now.into_iter()
            .map(|(host, names)| format!("Selected machine for {}: {host}", names.join(", "))),
    );
    out
}

/// The model that wrote a role's post, after its time.
pub(crate) fn model_name(p: &Post, nav: Option<&Nav>, k: &Kit) -> Option<El> {
    model_pick::written_by(p, nav).map(|model| {
        text(format!("· {model}"))
            .font(k.ty.small)
            .color(k.c.text_muted)
    })
}

/// Common field setup; each screen supplies its own draft and edit/send callbacks.
pub(crate) fn field(edit: &TextEdit, placeholder: String, label: &str, k: &Kit) -> TextArea {
    TextArea::new(edit)
        .selection_color(crate::ui::theme::selection(k))
        .auto_grow(2, 64)
        .width(None)
        .placeholder(placeholder)
        .label(label)
        .return_inserts_newline(cfg!(target_os = "ios"))
}

/// Draw the same platform box around a screen's field and controls.
pub(crate) enum BoxParts<'a> {
    Phone(phone_box::Parts),
    Mac(mac_box::Parts<'a>),
}

pub(crate) fn box_view(parts: BoxParts<'_>, device: &Device, k: &Kit) -> El {
    match parts {
        BoxParts::Phone(parts) => phone_box::view(parts, device, k),
        BoxParts::Mac(parts) => mac_box::view(parts, device, k),
    }
}
