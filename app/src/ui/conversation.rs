//! Shared conversation controls: the post row's author layout and the message box's
//! platform-specific shell. Screens supply their own text, actions and send state.

use rune::{El, TextEdit, col, el, row, text};
use rune_kit::{Kit, TextArea};

use super::{Device, home, image, mac_box, mark, phone_box};
use crate::client::nav::Nav;
use crate::client::thread::Post;

/// The time displayed alongside a post's author.
pub(crate) fn hm(at: i64) -> String {
    let time = super::local(at);
    format!("{:02}:{:02}", time.hour, time.minute)
}

/// A post's picture, author, time and content. `first` is true for the first post under a day
/// line, which keeps the smaller space above its header.
pub(crate) fn post(
    p: &Post,
    nav: Option<&Nav>,
    first: bool,
    extra: Option<El>,
    said: El,
    k: &Kit,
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
        .child(text(hm(p.at)).font(k.ty.small).color(k.c.text_faint));
    if let Some(extra) = extra {
        head = head.w_full().child(el().grow(1.0)).child(extra);
    }
    let main = col().grow(1.0).min_w(0.0).gap(2.0).child(head);
    out.child(main.child(said))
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
