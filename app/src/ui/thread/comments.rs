//! Adapter for the ticket's single comment conversation. A stable ticket identity keeps drafts
//! and callbacks intact before and after the server creates the first comment thread.
use super::*;
use rune::{El, col, text};
use rune_kit::{Button, Kit};

#[derive(Clone)]
pub(super) struct Comment {
    pub ticket: String,
    pub role: String,
}

pub(in crate::ui) fn build(st: &mut State, origin: String, ticket: String, role: String) -> Thread {
    let id = u64::MAX
        - ticket
            .trim_start_matches("t-")
            .parse::<u64>()
            .expect("ticket id");
    let mut t = super::build(st, origin, id, "Comments".into(), None, None);
    t.comment = Some(Comment { ticket, role });
    t
}
pub(super) fn read(
    fetch: &dyn crate::client::Fetch,
    origin: &str,
    id: u64,
    c: &Comment,
) -> Result<client::Thread, crate::client::ReadError> {
    let detail = crate::client::ticket::get(fetch, origin, &c.ticket)?
        .ok_or(crate::client::ReadError::NotYard)?;
    let meta = detail.comments.ok_or(crate::client::ReadError::NotYard)?;
    if meta.to.is_none() {
        return Err(crate::client::ReadError::NotYard);
    }
    match meta.topic {
        Some(topic) => client::get(fetch, origin, topic),
        // No thread exists yet, so there are no persisted picks or server capabilities to
        // infer here. The composer offers the destination role's capabilities from nav.
        None => serde_json::from_value(
            serde_json::json!({"id":id,"title":"Comments","state":"open","posts":[],"to":c.role}),
        )
        .map_err(|_| crate::client::ReadError::NotYard),
    }
}

pub(in crate::ui) fn view(t: &Thread, k: &Kit, device: &Device) -> El {
    let id = t.id;
    let mut list = col().w_full();
    match &t.read {
        Read::Ready(r) => {
            let start = r
                .posts
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, p)| p.kind != "event")
                .nth(20)
                .map_or(0, |(i, _)| i + 1);
            list = list
                .child(view::posts(
                    t,
                    &r.posts[start..],
                    |_| true,
                    &mut None,
                    &mut None,
                    k,
                    device.phone,
                ))
                .children(conversation::activity(
                    r,
                    (device.now)(),
                    &Default::default(),
                    k,
                ));
        }
        Read::Loading => {
            list = list.child(
                text("Loading comments")
                    .font(k.ty.small)
                    .color(k.c.text_muted),
            )
        }
        Read::Failed => {
            list = list
                .child(
                    text("Could not read comments")
                        .font(k.ty.small)
                        .color(k.c.danger.fg),
                )
                .child(
                    Button::new("Try again")
                        .on_press(move |st: &mut State| refresh(st, id))
                        .build(k),
                )
        }
    }
    conversation::Conversation::new(list, view::reply(t, k, device)).mount(col().w_full())
}
pub(super) fn visible(st: &mut State, id: u64, post: u64) {
    if st.hidden || st.behind || !matches!(st.conversation_top(), Screen::Thread(t) if t.id == id) {
        return;
    }
    if let Some(t) = find(st, id) {
        t.seen = t.seen.max(post);
    }
    mark_seen(st, id);
}
