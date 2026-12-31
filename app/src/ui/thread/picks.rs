//! Thread drafts, text helpers and model picks.

use super::*;

/// The roles the nav names: what `@role` makes a pill of.
pub(in crate::ui) fn roles(nav: Option<&Nav>) -> Vec<String> {
    nav.map(|n| n.roles.keys().cloned().collect())
        .unwrap_or_default()
}

/// What `edit` sends ([`rich::sendable`]), with the roles and names of `nav`.
pub(in crate::ui) fn sendable(nav: Option<&Nav>, edit: &TextEdit) -> String {
    let names = nav.map(Nav::display_names).unwrap_or_default();
    rich::sendable(edit, &roles(nav), &names)
}

/// The draft of thread `id`, or a spare one when the thread has closed under an edit.
pub(in crate::ui) fn draft(st: &mut State, id: u64) -> &mut TextEdit {
    let host = st
        .nav
        .entries()
        .iter()
        .rev()
        .copied()
        .find(|host| matches!(st.conversation_at(*host), Screen::Thread(t) if t.id == id));
    let State {
        screens,
        hosted_conversations,
        spare,
        ..
    } = st;
    hosted_conversations
        .iter_mut()
        .chain(screens.iter_mut())
        .filter(|(i, _)| host == Some(*i))
        .find_map(|(_, s)| {
            let s = match s {
                Screen::Ticket(t) => &mut t.comments.conversation.as_deref_mut()?.1,
                s => s,
            };
            match s {
                Screen::Thread(t) if t.id == id => Some(&mut t.draft),
                _ => None,
            }
        })
        .unwrap_or(spare)
}

/// Converts what was just typed (app.md, The box on the Mac), then keeps the draft with the app's
/// settings as the Markdown it would send, so leaving the thread or the app does not lose it.
pub(in crate::ui) fn keep_draft(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    // The iPhone's plain box opens the `@` list as the rich one does.
    let at = mention::opened_at(t);
    let open = mention::of_skills(t);
    mention::follow(t, &t.before.clone());
    if mention::of_skills(t) && !open {
        crate::ui::skills::opened(st);
    }
    let Some(t) = find(st, id) else {
        return;
    };
    if t.draft.is_rich() {
        // The `@` of the list this box opened is where a name typed from it begins.
        let names = t
            .nav
            .as_ref()
            .map(|n| n.display_names())
            .unwrap_or_default();
        let roles = mention::offered(t, roles(t.nav.as_ref()));
        if rich::typed(&mut t.draft, &t.before, &roles, &names, at) {
            // The name the list was open on is picked: the list is done with.
            mention::picked(t);
        }
    }
    t.before = t.draft.text.clone();
    if t.editing.is_some() {
        return edit::keep(st, id);
    }
    let words = rich::to_markdown(&t.draft);
    let (key, pills) = (draft_key(&t.origin, id), rich::pills(&t.draft));
    let picked = mention::keep_picked(t);
    let unfinished = mention::unfinished(t);
    mac_box::keep_pills(st, &key, &words, pills);
    let unfinished_key = mention::unfinished_key(&key);
    if let Some(unfinished) = unfinished {
        st.put(&unfinished_key, &unfinished);
    } else {
        st.unset(&unfinished_key);
    }
    let picked_key = mention::picked_key(&key);
    if picked.is_empty() {
        st.unset(&picked_key);
    } else {
        st.put(&picked_key, &picked);
    }
    if words.is_empty() {
        st.unset(&key);
    } else {
        st.put(&key, &words);
    }
}

/// The first part of `body` past `long` bytes, cut at a line end unless that splits a link.
pub(in crate::ui) fn cut_at(body: &str, long: usize) -> Option<&str> {
    if body.len() <= long {
        return None;
    }
    let mut end = long;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let head = &body[..end];
    end = head.rfind('\n').unwrap_or(end);
    end = super::super::link_cut::extend(body, end);
    (end < body.len()).then_some(&body[..end])
}

pub(super) fn toggle(
    set: impl Fn(&mut Thread) -> &mut HashSet<u64> + 'static,
    id: u64,
    post: u64,
) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(t) = find(st, id) {
            let open = set(t);
            if !open.remove(&post) {
                open.insert(post);
            }
        }
    }
}

/// The words of a query, as search splits them: punctuation separates words.
pub(crate) fn words(query: &str) -> Vec<&str> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Writes a pick of the thread's model or effort at once. The box shows it while the write is
/// out; a write refused or not answered puts the old one back and says why.
pub(crate) fn pick(st: &mut State, id: u64, group: Group, value: Option<String>) {
    let Some(origin) = st.kept() else {
        return;
    };
    let Some(t) = find(st, id) else {
        return;
    };
    let sent = value.unwrap_or_else(|| "auto".into());
    t.pending.set(group, Some(sent.clone()));
    t.error = None;
    // Ticket picks travel atomically with the next comment, including the first one.
    if t.comment.is_some() {
        return;
    }
    // With a write out, this pick waits for its answer: two in flight could land in either order.
    if st.picks_out.insert((id, group), sent.clone()).is_none() {
        write_pick(st, origin, id, group, sent);
    }
}

/// Sends one pick, then the newest one made while it was out. Kept in `State`, not on the
/// screen, so that leaving the thread drops no pick.
pub(super) fn write_pick(st: &mut State, origin: String, id: u64, group: Group, sent: String) {
    let body = match group {
        Group::Model => serde_json::json!({ "model": sent }),
        Group::Effort => serde_json::json!({ "effort": sent }),
    };
    let to = origin.clone();
    #[cfg(test)]
    {
        st.pick_writes += 1;
    }
    let started = super::super::run(
        st,
        move |fetch: &dyn crate::client::Fetch| client::act(fetch, &to, id, "model", &body),
        move |st, answer, _| {
            if answer.is_ok()
                && let Some(t) = find(st, id)
                && let Read::Ready(thread) = &mut t.read
            {
                match group {
                    Group::Model => thread.model_pick = Some(sent.clone()),
                    Group::Effort => thread.effort_pick = Some(sent.clone()),
                }
            }
            // A read already out may say an older pick, even where the next write is refused:
            // this one takes its place.
            refresh(st, id);
            // A newer pick replaces this answer, a refusal included.
            if let Some(next) = st.picks_out.get(&(id, group)).filter(|n| **n != sent) {
                let next = next.clone();
                write_pick(st, origin, id, group, next);
                return;
            }
            st.picks_out.remove(&(id, group));
            let Some(t) = find(st, id) else {
                return;
            };
            t.pending.set(group, None);
            if let Err(e) = answer {
                t.error = Some(e.line());
            }
        },
    );
    if !started {
        st.picks_out.remove(&(id, group));
    }
}
