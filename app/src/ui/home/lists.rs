//! Home channels, Direct rows and list states.

use super::*;
use crate::ui;

/// "Direct" and a row per role: its mark or picture with the dot of its state, its name, bold
/// while a Direct thread with it holds an unread post, and its count of unread threads
/// (console-api.md, "A role's row under Direct"). Roles with a Direct thread come first, in the
/// nav's order; those with none come last.
pub(super) fn direct(nav: &Nav, k: &Kit) -> El {
    let mut out = col().w_full().child(heading("Direct", k));
    let (with, without): (Vec<_>, Vec<_>) = nav.direct.iter().partition(|d| d.last_at.is_some());
    for d in with.into_iter().chain(without) {
        let shown = name(&d.role);
        let state = d.state;
        let label = match state {
            Some(state) => format!("{shown}, {}", state.word()),
            None => shown.clone(),
        };
        let label = with_unread(label, d.unread);
        let picture = nav.drawn(&d.role);
        let mut face = mark::view(d.mark.as_ref(), picture, &d.role, 22.0, false, k);
        // A state's dot has the corner the session's dot would.
        let dot = match state {
            Some(state) => Some(mark::state_dot(&d.role, state, k)),
            None => d.reading.then(|| mark::running_dot(&d.role, 22.0, k)),
        };
        let role = d.role.clone();
        let open = move |st: &mut State| channel::open(st, Place::Role(role.clone()));
        // The dot stands beside the picture's control, not in it, and takes its own press: the
        // control under it would else have it. A press on the dot is the row's.
        if image::face::opens(&d.role, picture).is_some() {
            let dot = dot.map(|dot| dot.a11y_hidden().on_press(open.clone()));
            face = el()
                .w(22.0)
                .h(22.0)
                .child(image::face::in_row(face, &d.role, picture, 22.0))
                .children(dot);
        } else {
            face = face.children(dot);
        }
        let row = press_row(format!("role-{}", d.role), label, open);
        let mut line = image::face::action(row, &d.role, picture)
            .child(face)
            .child(
                text(shown)
                    .font(if d.unread > 0 {
                        k.ty.ui_medium
                    } else {
                        k.ty.ui
                    })
                    .color(k.c.text_base)
                    .grow(1.0)
                    .fit(k),
            );
        if d.unread > 0 {
            line = line.child(count(d.unread, k));
        }
        out = out.child(line);
    }
    out
}

/// A row's accessible name with its unread count after it ("Ada, idle, 2 unread"); the name
/// alone when nothing is unread.
pub(super) fn with_unread(label: String, unread: u32) -> String {
    if unread > 0 {
        format!("{label}, {unread} unread")
    } else {
        label
    }
}

/// What stands before a channel's name: one mark for every channel, since the app reads no `kind`
/// to tell a piece of work from a stream.
pub(in crate::ui) fn channel_sign() -> &'static rune::Icon {
    &ui::icons::DIAMOND
}

/// A channel's mark in its column, `width` points wide, before the name.
pub(in crate::ui) fn sign_column(sign: &'static rune::Icon, width: f32, k: &Kit) -> El {
    row()
        .w(width)
        .shrink_by(0.0)
        .center_y()
        .child(ui::icons::mark(sign, k.ty.ui.size, k.c.text_faint))
}

/// General, then every channel in the order the nav gives them; hidden ones are left out. On the
/// phone (`more` is `Some`) six are shown before "More channels" (console-api.md, The phone).
pub(super) fn channels(nav: &Nav, more: Option<bool>, k: &Kit, hover: bool) -> El {
    let g = &nav.general;
    let sign = channel_sign();
    let mut rows = vec![(
        "general",
        Channel::General,
        &ui::icons::HASH,
        "General".to_string(),
        g.unread,
        g.needs_you,
    )];
    rows.extend(nav.works.iter().filter(|w| !w.hidden).map(|w| {
        let channel = Channel::Work(w.slug.clone());
        (
            w.slug.as_str(),
            channel,
            sign,
            w.name.clone(),
            w.unread,
            w.needs_you,
        )
    }));
    let (long, n) = (
        rows.len() > 6,
        if more == Some(false) { 6 } else { usize::MAX },
    );
    let rows = rows.into_iter().take(n);
    // The heading, with "+" for a new channel beside it (app.md, "New channel").
    let add = ui::icons::glyph(&ui::icons::PLUS, "New channel")
        .on_press(ui::new_channel::open)
        .build(k)
        .key("channels-new");
    // On the Mac the "+" shows while the heading or a row is hovered or it has focus; a touch
    // screen has no hover, so the phone always draws it.
    let add = if hover {
        add.group_opacity(0.0, 1.0)
    } else {
        add
    };
    // Pinned over the heading's right end, so the rows under it keep their places.
    let head = el()
        .w_full()
        .child(heading("Channels", k).w_full())
        .child(add.pin(None, Some(2.0), Some(4.0), None));
    let mut out = col().w_full().child(head);
    if hover {
        out = out.hover_group();
    }
    for (slug, channel, sign, shown, unread, _) in rows {
        let place = Place::Channel(channel, shown.clone());
        let open = move |st: &mut State| channel::open(st, place.clone());
        let label = with_unread(shown.clone(), unread);
        let mut line = press_row(format!("channel-{slug}"), label, open)
            .child(sign_column(sign, k.text_size(22.0), k))
            .child(
                text(shown)
                    .font(if unread > 0 { k.ty.ui_medium } else { k.ty.ui })
                    .color(k.c.text_base)
                    .grow(1.0)
                    .fit(k),
            );
        if unread > 0 {
            line = line.child(count(unread, k));
        }
        out = out.child(line);
    }
    if let Some(more) = more.filter(|_| long) {
        let label = if more {
            "Fewer channels"
        } else {
            "More channels"
        };
        let flip = |st: &mut State| find(st).into_iter().for_each(|h| h.more = !h.more);
        out = out.child(
            press_row("channels-more".into(), label.into(), flip).child(
                text(label)
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .fit(k),
            ),
        );
    }
    if nav.works.iter().any(|w| w.hidden) {
        out = out.child(
            press_row(
                "channels-hidden".into(),
                "Hidden channels".into(),
                ui::hidden::open,
            )
            .child(
                text("Hidden channels")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .truncate(),
            ),
        );
    }
    out
}

/// Loading, or the failed read with its two ways on; `None` when the lists are read.
pub(super) fn not_ready(home: &Home, k: &Kit) -> Option<El> {
    match &home.read {
        Read::Ready(_) => None,
        Read::Loading => Some(
            col().w_full().px(16.0).pt(8.0).child(
                text("Loading")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .key("home-loading"),
            ),
        ),
        Read::Failed => Some(
            col()
                .w_full()
                .px(16.0)
                .pt(8.0)
                .gap(12.0)
                .child(
                    text(format!("Could not reach Yard at {}", home.origin))
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .wrap()
                        .key("home-error"),
                )
                .child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .gap(8.0)
                        .child(
                            Button::new("Try again")
                                .on_press(refresh)
                                .build(k)
                                .key("try-again"),
                        )
                        .child(
                            Button::new("Change address")
                                .variant(ButtonVariant::Ghost)
                                .on_press(field::change_address)
                                .build(k)
                                .key("change-address"),
                        ),
                ),
        ),
    }
}

/// The list under the header, which scrolls; a pull past its top reads again.
pub(super) fn list(home: &Home, body: El, least: f32, k: &Kit) -> El {
    let pull = Rc::clone(&home.pull);
    let body = col()
        .w_full()
        .children(home.busy.then(|| {
            row().w_full().justify_center().py(8.0).child(
                Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("pull-spinner"),
            )
        }))
        .child(body);
    col()
        .key("home-list")
        .w_full()
        .grow(1.0)
        .min_h(least)
        .scroll(ScrollSpec::default())
        // A list whose rows fit still pans on a pull, so a short list can be pulled.
        .always_bounce_y(true)
        .on_scroll_offset(move |at: ScrollPos| pull.set(at.offset[1]))
        .child(body)
}
