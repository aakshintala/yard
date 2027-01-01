//! The complete channel and Direct message list and composer. State and sends stay in
//! the parent; the shared conversation component mounts these together below a screen header.

use super::*;

fn list(c: &Channel, k: &Kit, device: &Device) -> El {
    // Chat is at most 860 points wide, centred in the column (console-api.md, "The Mac's shell, from 900px").
    let mut rows = col().w_full().max_w(CHAT).grow(1.0).pb(8.0).child(
        // The top of the list: once it is on screen, the page of older threads is read.
        el().key("channel-top").w_full().h(1.0).on_layout(
            |st: &mut State, [_, y, _, _]: [f32; 4]| {
                if let Some(c) = find(st) {
                    c.start = y;
                }
                let shown = find(st)
                    .filter(|c| c.laid >= 2)
                    .and_then(|c| c.view)
                    .is_some_and(|[_, top, _, h]| y >= top - 1.0 && y <= top + h);
                // Its own move counts as a layout: the list's rect may not change again once it
                // has stuck to the bottom, and the top is reached by scrolling.
                if let Some(c) = find(st) {
                    c.laid = c.laid.saturating_add(1);
                }
                if shown
                    && find(st).is_some_and(|c| {
                        c.seek_scrolled();
                        c.seek_due.is_none()
                    })
                {
                    top_shown(st);
                }
            },
        ),
    );
    rows = match c.blank {
        Some(blank) => rows.pt(blank),
        None => rows.justify_end(),
    };
    if c.pull_busy {
        rows = rows.child(
            row().w_full().justify_center().py(8.0).child(
                rune_kit::Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("channel-pull-spinner"),
            ),
        );
    }
    match c.read {
        Read::Loading => {
            rows = rows.child(
                text("Loading")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .px(16.0)
                    .key("channel-loading"),
            )
        }
        Read::Failed => {
            rows = rows.child(
                col()
                    .px(16.0)
                    .gap(8.0)
                    .child(
                        text("Could not read the threads")
                            .font(k.ty.ui)
                            .color(k.c.text_base)
                            .key("channel-error"),
                    )
                    .child(
                        row().child(
                            Button::new("Try again")
                                .on_press(reload)
                                .build(k)
                                .key("channel-try-again"),
                        ),
                    ),
            )
        }
        Read::Ready if c.rows.is_empty() && c.messages.is_empty() => {
            rows = rows.child(
                text("No threads yet")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .px(16.0)
                    .fit(k)
                    .key("channel-empty"),
            )
        }
        Read::Ready => rows = rows.child(rows::stack(c, day, k, device)),
    }
    let (reach, last) = (Rc::clone(&c.reach), Rc::clone(&c.last));
    card::follow(
        col()
            .key("channel-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .items_center()
            .scroll(ScrollSpec::stick_bottom())
            .always_bounce_y(true)
            .on_scroll_offset(move |at: ScrollPos| {
                reach.set(Some([at.offset[1], at.max[1]]));
                last.set(reach.get());
            })
            .keyboard_dismiss_mode(rune::KeyboardDismissMode::OnDrag)
            .on_layout(|st: &mut State, rect: [f32; 4]| {
                if let Some(c) = find(st) {
                    c.view = Some(rect);
                    c.laid = c.laid.saturating_add(1);
                }
                direct::check(st);
            })
            .child(rows),
        device,
    )
}

/// Explain only an unaddressed channel route; a tag wins over the channel setting.
fn recipient(c: &Channel) -> Option<String> {
    let Place::Channel(channel, _) = &c.place else {
        return None;
    };
    let draft = c.draft.sending(&c.names);
    if draft.to.is_some() || !draft.tags.is_empty() {
        return None;
    }
    let nav = c.nav.as_ref()?;
    nav.triage.as_ref()?;
    let answer = match channel {
        crate::client::topics::Channel::Work(slug) => nav
            .works
            .iter()
            .find(|work| &work.slug == slug)?
            .answers
            .as_deref(),
        crate::client::topics::Channel::General => None,
    };
    let role = match answer {
        None => nav.triage.as_deref(),
        Some(id) => match nav.roles.get(id) {
            None => nav.triage.as_deref(),
            Some(role) if role.takes_activations == Some(true) => Some(id),
            Some(role) if role.takes_activations == Some(false) => nav.triage.as_deref(),
            _ => None,
        },
    };
    Some(match role {
        Some(id) => format!(
            "New thread goes to {}",
            nav.display_names().get(id).map_or(id, String::as_str)
        ),
        None => "Recipient unavailable".to_owned(),
    })
}

/// The foot: why a send failed, recipient, attachments and the box.
fn foot(c: &Channel, k: &Kit, device: &Device) -> El {
    let mut out = col()
        .key("compose-foot")
        .w_full()
        .px(12.0)
        .pt(4.0)
        .pb(12.0)
        .gap(6.0)
        .on_drop_files(|st: &mut State, paths, tx| {
            attach::dropped(st, Some(Target::NewThread), paths, tx)
        });
    if let Some(line) = c.said() {
        out = out.child(
            text(line)
                .font(k.ty.small)
                .color(k.c.text_base)
                .wrap()
                .key("compose-line"),
        );
    }
    if let Some(line) = recipient(c) {
        out = out.child(
            text(line)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key("channel-recipient"),
        );
    }
    if let Some(panel) = compose::panel(&c.draft, &c.names, pick, k) {
        out = out.child(panel);
    }
    let chips = attach::chips(&c.files, Target::NewThread, c.sending, k);
    let hooks = compose::Hooks {
        edit,
        changed,
        key,
        send,
        paste,
    };
    let offer = model_pick::offer_new(&c.draft.sending(&c.names), c.nav.as_ref());
    let open = device.picking == Some(Target::NewThread);
    let picker = model_pick::control(
        Target::NewThread,
        offer,
        &c.draft.picked,
        open,
        c.sending,
        device.phone,
        k,
    );
    if device.phone {
        return out.child(super::super::phone_box::channel(
            c, chips, hooks, device, picker, k,
        ));
    }
    let (sending, checking) = (c.sending, c.checking());
    let field = mac_box::area(
        compose::area(&c.draft, sending, &c.draft.placeholder(&c.files), hooks)
            .selection_color(crate::ui::theme::selection(k)),
        Target::NewThread,
        1,
        device,
    )
    .build(k)
    .key("compose-text");
    let send = super::super::icons::send(match (sending, checking) {
        (true, _) => "Sending",
        (_, true) => "Checking",
        _ => "Send",
    })
    .disabled(sending || checking || c.draft.blank())
    .on_press(|st: &mut State| send(st))
    .build(k)
    .key("compose-send");
    let parts = mac_box::Parts {
        to: Target::NewThread,
        edit: &c.draft.edit,
        field,
        send,
        sending,
        attach: true,
        picker,
    };
    out.children(chips)
        .child(mac_box::view(parts, device, k).key("compose"))
}

pub(in crate::ui) fn conversation(
    c: &Channel,
    k: &Kit,
    device: &Device,
) -> super::super::conversation::Conversation {
    super::super::conversation::Conversation::new(
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(list(c, k, device))
            .children(unread::pill(c, k)),
        row()
            .w_full()
            .justify_center()
            .child(foot(c, k, device).max_w(CHAT)),
    )
}
