//! Ticket Overview comments: the shared conversation rows and box, ticket-keyed drafts,
//! sending through the ticket endpoint, and reads and seen receipts for the open section.

use rune::{El, TextEdit, Tx, col, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Read, Tab, Ticket, find};
use crate::client::{self, thread};
use crate::ui::{Device, State, attach::Target, conversation, mac_box, phone_box, rich};

#[derive(Default)]
pub(super) struct Comments {
    pub(super) draft: TextEdit,
    before: String,
    pub(super) thread: Option<thread::Thread>,
    pub(super) sending: bool,
    pub(super) reading: bool,
    error: Option<String>,
    failed: bool,
    pub(super) seen: u64,
    visible: u64,
    marking: bool,
    opening_mark: Option<u64>,
}

fn key(origin: &str, id: &str) -> String {
    format!("draft:ticket:{origin}:{id}")
}

pub(super) fn restored(st: &State, origin: &str, id: &str) -> Comments {
    let key = key(origin, id);
    let words = crate::prefs::get::<String>(&st.prefs, &key).unwrap_or_default();
    let draft = mac_box::restore(st, &key, &words, st.device.phone);
    Comments {
        before: draft.text.clone(),
        draft,
        sending: st
            .comment_sends
            .contains(&(origin.to_owned(), id.to_owned())),
        ..Comments::default()
    }
}

pub(in crate::ui) fn edit(st: &mut State, at: u64) -> Option<&mut TextEdit> {
    find(st, at).map(|t| &mut t.comments.draft)
}

pub(in crate::ui) fn busy(st: &mut State, at: u64) -> bool {
    find(st, at).is_some_and(|t| t.comments.sending)
}

pub(in crate::ui) fn changed(st: &mut State, at: u64) {
    let Some(t) = find(st, at) else { return };
    let c = &mut t.comments;
    rich::typed(&mut c.draft, &c.before, &[], &Default::default(), None);
    c.before = c.draft.text.clone();
    let key = key(&t.origin, &t.id);
    let words = rich::to_markdown(&c.draft);
    st.put(&key, &words);
}

pub(in crate::ui) fn send(st: &mut State, at: u64) {
    send_as(st, at, false);
}

fn send_as(st: &mut State, at: u64, again: bool) {
    let Some(t) = find(st, at) else { return };
    let Read::Ready(d) = &t.read else { return };
    if d.comments.as_ref().and_then(|c| c.to.as_ref()).is_none() || t.comments.sending {
        return;
    }
    let words = rich::to_markdown(&t.comments.draft);
    if words.trim().is_empty() {
        return;
    }
    t.comments.sending = true;
    t.comments.error = None;
    let (origin, id) = (t.origin.clone(), t.id.clone());
    let kept = key(&origin, &id);
    let sent = words.clone();
    let target = (origin.clone(), id.clone());
    if !st.comment_sends.insert(target.clone()) {
        return;
    }
    let cleanup = target.clone();
    let started = crate::ui::run(
        st,
        move |f: &dyn client::Fetch| client::ticket::comment(f, &origin, &id, &words),
        move |st, result, _| {
            st.comment_sends.remove(&target);
            let pages: Vec<_> = st
                .screens
                .iter_mut()
                .filter_map(|(_, s)| {
                    let crate::ui::Screen::Ticket(t) = s else {
                        return None;
                    };
                    if (&t.origin, &t.id) != (&target.0, &target.1) {
                        return None;
                    }
                    t.comments.sending = false;
                    Some(t.at)
                })
                .collect();
            match result {
                Ok(()) => {
                    if crate::prefs::get::<String>(&st.prefs, &kept).as_deref() == Some(&sent) {
                        st.unset(&kept);
                    }
                    for page in pages {
                        if let Some(t) = find(st, page)
                            && rich::to_markdown(&t.comments.draft) == sent
                        {
                            t.comments.draft = TextEdit::default();
                            t.comments.before.clear();
                        }
                        if st.nav.entries().contains(&page) {
                            super::refresh(st, page);
                        }
                    }
                }
                Err(client::picture::WriteError::SignIn) if !again => {
                    crate::ui::signin::refused(
                        st,
                        Box::new(move |st, signed| {
                            if signed {
                                send_as(st, at, true);
                            } else {
                                for page in pages {
                                    if let Some(t) = find(st, page) {
                                        t.comments.error =
                                            Some(client::picture::WriteError::SignIn.line());
                                    }
                                }
                            }
                        }),
                    );
                }
                Err(e) => {
                    for page in pages {
                        if let Some(t) = find(st, page) {
                            t.comments.error = Some(e.line());
                        }
                    }
                }
            }
        },
    );
    if !started {
        st.comment_sends.remove(&cleanup);
        if let Some(t) = find(st, at) {
            t.comments.sending = false;
            t.comments.error = Some(client::picture::WriteError::NoAnswer.line());
        }
    }
}

/// Uses the thread's five-second schedule; no reads while another tab or page covers it.
pub(super) fn refresh(st: &mut State, at: u64) {
    let Some(t) = find(st, at) else { return };
    if t.tab != Tab::Overview || t.comments.reading {
        return;
    }
    let Read::Ready(d) = &t.read else { return };
    let Some(c) = d.comments.as_ref().filter(|c| c.to.is_some()) else {
        return;
    };
    let Some(topic) = c.topic else {
        t.comments.thread = None;
        return;
    };
    let origin = t.origin.clone();
    t.comments.reading = true;
    let started = crate::ui::run(
        st,
        move |f: &dyn client::Fetch| thread::get(f, &origin, topic),
        move |st, result, _| {
            let Some(t) = find(st, at) else { return };
            t.comments.reading = false;
            match result {
                Ok(thread) => {
                    t.comments.opening_mark.get_or_insert(thread.mark);
                    t.comments.thread = Some(thread);
                    t.comments.failed = false;
                }
                Err(_) => t.comments.failed = true,
            }
            let visible = t.comments.visible;
            if visible > 0 {
                seen(st, at, visible);
            }
        },
    );
    if !started && let Some(t) = find(st, at) {
        t.comments.reading = false;
        t.comments.failed = true;
    }
}

pub(in crate::ui) fn tick(st: &mut State) -> bool {
    let at = match st.top() {
        crate::ui::Screen::Ticket(t) if t.tab == Tab::Overview => t.at,
        _ => return false,
    };
    refresh(st, at);
    true
}

/// Only visible comments count as seen, never a hidden Overview or a covered ticket.
fn seen(st: &mut State, at: u64, post: u64) {
    if st.hidden || st.behind {
        return;
    }
    if !matches!(st.top(), crate::ui::Screen::Ticket(t) if t.at == at && t.tab == Tab::Overview) {
        return;
    }
    let Some(t) = find(st, at) else { return };
    t.comments.visible = t.comments.visible.max(post);
    let post = t.comments.visible;
    if t.comments.marking || post <= t.comments.seen {
        return;
    }
    let Some(thread) = &t.comments.thread else {
        return;
    };
    let (origin, topic, mark) = (
        t.origin.clone(),
        thread.id,
        if t.comments.seen == 0 {
            t.comments.opening_mark.unwrap_or(0)
        } else {
            0
        },
    );
    t.comments.marking = true;
    let started = crate::ui::run(
        st,
        move |f: &dyn client::Fetch| thread::seen(f, &origin, topic, post, mark),
        move |st, result, _| {
            if let Some(t) = find(st, at) {
                t.comments.marking = false;
                if result.is_ok() {
                    t.comments.seen = post;
                    let visible = t.comments.visible;
                    if visible > post {
                        seen(st, at, visible);
                    }
                }
            }
        },
    );
    if !started && let Some(t) = find(st, at) {
        t.comments.marking = false;
    }
}

fn open(st: &mut State, at: u64) {
    let Some(t) = find(st, at) else { return };
    let Read::Ready(d) = &t.read else { return };
    let Some(topic) = d.comments.as_ref().and_then(|c| c.topic) else {
        return;
    };
    let origin = t.origin.clone();
    crate::ui::thread::open(st, origin, topic, "Comments".into());
}

pub(super) fn view(t: &Ticket, d: &client::ticket::Detail, k: &Kit, device: &Device) -> Option<El> {
    let meta = d.comments.as_ref().filter(|c| c.to.is_some())?;
    let at = t.at;
    let to = Target::Ticket(at);
    let c = &t.comments;
    let mut out = col().key("ticket-comments").w_full().gap(12.0).child(
        text("Comments")
            .font(super::heading(k))
            .color(k.c.text_base)
            .role("link")
            .label("Comments")
            .key("ticket-comments-heading")
            .on_press(move |st: &mut State| open(st, at)),
    );
    if meta.count > 20
        || c.thread
            .as_ref()
            .is_some_and(|th| th.posts.iter().filter(|p| p.kind != "event").count() > 20)
    {
        out = out.child(
            Button::new("Show earlier")
                .variant(ButtonVariant::Ghost)
                .on_press(move |st: &mut State| open(st, at))
                .build(k)
                .key("ticket-comments-earlier"),
        );
    }
    if let Some(th) = &c.thread {
        let start = th
            .posts
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, p)| p.kind != "event")
            .nth(20)
            .map(|(i, _)| i + 1)
            .unwrap_or(0);
        for p in &th.posts[start..] {
            let post = p.id;
            let row = if p.kind == "event" {
                conversation::event(p, k)
            } else {
                let body = super::prose(
                    format!("ticket-comment-{}", p.id),
                    &p.text,
                    &super::known(t, d),
                    k,
                );
                conversation::post(p, t.nav.as_ref(), false, None, None, body, k)
            };
            out = out.child(
                row.on_visible(move |st: &mut State, visible: bool, _: &mut Tx| {
                    if visible {
                        seen(st, at, post);
                    }
                }),
            );
        }
        out = out.children(conversation::activity(th, (device.now)(), k));
    } else if meta.topic.is_some() && !c.failed {
        out = out.child(
            text("Loading comments")
                .font(k.ty.small)
                .color(k.c.text_muted),
        );
    }
    if c.failed {
        out = out
            .child(
                text("Could not read comments")
                    .font(k.ty.small)
                    .color(k.c.danger.fg),
            )
            .child(
                Button::new("Try again")
                    .on_press(move |st: &mut State| refresh(st, at))
                    .build(k),
            );
    }
    if let Some(error) = &c.error {
        out = out.child(
            text(error.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .key("ticket-comment-error"),
        );
    }
    let hint = format!(
        "Comment to {}",
        crate::ui::home::name(meta.to.as_deref().unwrap_or_default())
    );
    let field = conversation::field(&c.draft, hint, "Comment", k)
        .read_only(c.sending)
        .on_edit_opt(move |st: &mut State| edit(st, at))
        .on_change(move |st: &mut State, _| changed(st, at))
        .on_submit(move |st: &mut State, _| send(st, at))
        .on_input_paste(move |st: &mut State, clip: &rune::ClipboardContent, _| {
            mac_box::paste(st, to, clip)
        });
    let field = if device.phone {
        phone_box::area(field, to, device)
    } else {
        mac_box::area(field, to, 2, device)
    };
    let field = field.build(k).key("ticket-comment");
    let ready = !c.sending && !c.draft.text.trim().is_empty();
    let parts = if device.phone {
        conversation::BoxParts::Phone(phone_box::Parts {
            to,
            field,
            field_key: "ticket-comment",
            label: "Comment",
            text: c.draft.text.clone(),
            full: !c.draft.text.trim().is_empty(),
            ready,
            send_key: "ticket-comment-send",
            send_label: "Send",
            sending: c.sending,
            chips: None,
            editing: false,
            picker: None,
        })
    } else {
        conversation::BoxParts::Mac(mac_box::Parts {
            to,
            edit: &c.draft,
            field,
            send: crate::ui::icons::send("Send")
                .disabled(!ready)
                .on_press(move |st: &mut State| send(st, at))
                .build(k)
                .key("ticket-comment-send"),
            sending: c.sending,
            attach: false,
            picker: None,
        })
    };
    Some(
        out.child(conversation::box_view(parts, device, k))
            .on_focus_within_change(move |_: &mut State, focused: bool, tx: &mut Tx| {
                if focused {
                    tx.scroll_into_view("ticket-comment-send");
                }
            }),
    )
}
