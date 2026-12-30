//! Ticket Overview's single conversation: metadata and navigation only. Messages and the
//! composer are drawn and operated by the shared thread implementation.
use super::{Read, Tab, Ticket, find};
use crate::client;
use crate::ui::{Device, Screen, State, thread};
use rune::{El, col, text};
use rune_kit::{Button, ButtonVariant, Kit};

#[derive(Default)]
pub(in crate::ui) struct Comments {
    pub(in crate::ui) conversation: Option<Box<(u64, Screen)>>,
}
impl Comments {
    pub(super) fn thread(&self) -> Option<&thread::Thread> {
        match &self.conversation.as_ref()?.1 {
            Screen::Thread(t) => Some(t),
            _ => None,
        }
    }
}
pub(super) fn restored(_: &State, _: &str, _: &str) -> Comments {
    Comments::default()
}
pub(super) fn refresh(st: &mut State, at: u64) {
    let Some(t) = find(st, at) else { return };
    if t.tab != Tab::Overview {
        return;
    }
    let Read::Ready(d) = &t.read else { return };
    let Some(meta) = d.comments.as_ref().filter(|c| c.to.is_some()) else {
        t.comments.conversation = None;
        return;
    };
    let (origin, ticket, role) = (t.origin.clone(), t.id.clone(), meta.to.clone().unwrap());
    if t.comments.conversation.is_none() {
        let c = thread::comments::build(st, origin, ticket, role);
        let Some(t) = find(st, at) else { return };
        t.comments.conversation = Some(Box::new((at, Screen::Thread(c))));
    }
    let Some(c) = find(st, at).and_then(|t| t.comments.thread()) else {
        return;
    };
    if !c.reading {
        let id = c.id;
        thread::refresh(st, id);
    }
}
pub(in crate::ui) fn tick(st: &mut State) -> bool {
    let at = match st.top() {
        Screen::Ticket(t) if t.tab == Tab::Overview => t.at,
        _ => return false,
    };
    refresh(st, at);
    true
}
fn open(st: &mut State, at: u64) {
    let Some(t) = find(st, at) else { return };
    let Read::Ready(d) = &t.read else { return };
    let Some(topic) = d.comments.as_ref().and_then(|c| c.topic).or_else(|| {
        t.comments.thread().and_then(|c| match &c.read {
            thread::Read::Ready(r) if r.id != c.id => Some(r.id),
            _ => None,
        })
    }) else {
        return;
    };
    let origin = t.origin.clone();
    thread::open(st, origin, topic, "Comments".into());
}
pub(super) fn view(t: &Ticket, d: &client::ticket::Detail, k: &Kit, device: &Device) -> Option<El> {
    let meta = d.comments.as_ref().filter(|c| c.to.is_some())?;
    let at = t.at;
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
        || t.comments.thread().is_some_and(|c| {
            matches!(&c.read,
        thread::Read::Ready(r) if r.posts.iter().filter(|p| p.kind != "event").count() > 20)
        })
    {
        out = out.child(
            Button::new("Show earlier")
                .variant(ButtonVariant::Ghost)
                .on_press(move |st: &mut State| open(st, at))
                .build(k)
                .key("ticket-comments-earlier"),
        );
    }
    if let Some(c) = t.comments.thread() {
        out = out.child(thread::comments::view(c, k, device));
    }
    Some(out)
}
