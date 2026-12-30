//! Shared conversation controls: the post row's author layout and the message box's
//! platform-specific shell. Screens supply their own text, actions and send state.

use super::model_pick;
use rune::{Align, El, TextEdit, col, el, row, text};
use rune_kit::{Kit, TextArea};

use super::{Device, home, image, mac_box, mark, phone_box};
use crate::client::nav::Nav;
use crate::client::thread::Post;

/// The time displayed alongside a post's author.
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

/// A post's author, time and content; grouped posts omit the repeated author.
pub(crate) fn post(
    p: &Post,
    nav: Option<&Nav>,
    grouped: bool,
    extra: Option<El>,
    recipients: Option<String>,
    said: El,
    k: &Kit,
) -> El {
    let mut out = row()
        .key(format!("post-{}", p.id))
        .w_full()
        .gap(10.0)
        .pt(if grouped { 2.0 } else { 10.0 });
    let side = el().w(28.0);
    out = if grouped {
        out.child(side)
    } else {
        let picture = nav.and_then(|n| n.drawn(&p.sender));
        let drawn = mark::view(
            nav.and_then(|n| n.mark(&p.sender)),
            picture,
            &p.sender,
            28.0,
            false,
            k,
        );
        out.child(side.child(image::face::button(drawn, &p.sender, picture, 28.0)))
    };
    let mut main = col().grow(1.0).min_w(0.0).gap(2.0);
    if !grouped {
        let mut head = row()
            .gap(6.0)
            .center_y()
            .child(
                text(home::name(&p.sender))
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base),
            )
            .child(text(hm(p.at)).font(k.ty.small).color(k.c.text_faint))
            .children(model_name(p, nav, k))
            .children(recipients.map(|words| recipient_text(words, k)));
        // At a large text size the model's name goes to a line of its own.
        head = head.flex_wrap();
        if let Some(extra) = extra {
            head = head.w_full().child(el().grow(1.0)).child(extra);
        }
        main = main.child(head);
    }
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
        .wrap()
        .min_w(0.0)
        .shrink()
}

/// Quiet live work at the foot of either view of a thread.
pub(crate) fn activity(thread: &crate::client::thread::Thread, now: i64, k: &Kit) -> Option<El> {
    let lines: Vec<_> = thread
        .activity
        .iter()
        .filter_map(|a| {
            let state = match a.state.as_str() {
                "working" => "is working",
                "has_it" => "has it",
                _ => return None,
            };
            let minutes = (now.saturating_sub(a.since).max(0) / 60_000) as u64;
            Some(format!("{} {state}, {minutes} min", home::name(&a.role)))
        })
        .collect();
    (!lines.is_empty()).then(|| {
        text(lines.join(" · "))
            .font(k.ty.small)
            .color(k.c.text_muted)
            .wrap()
            .key("thread-working")
    })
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
