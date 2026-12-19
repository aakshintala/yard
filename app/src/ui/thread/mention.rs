//! The role list of a reply on the Mac (app.md, The box on the Mac): `@`, typed or pressed in
//! the controls row, opens the roles the nav names above the box, narrowed as letters are typed.
//! Up and Down move the mark, Return or Tab picks it, Escape closes. A pick is a pill, and the
//! pills in the box are the tags the reply is sent with.

use rune::{Key, KeyEvent, TextEdit, el, row, text};
use rune_kit::Kit;

use super::{Thread, find, keep_draft};
use crate::ui::compose::Names;
use crate::ui::{State, home, rich};

/// An open list: where the `@` that opened it stands, and the row marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mention {
    at: usize,
    marked: usize,
}

/// What is typed after the list's `@`, up to the caret; `None` once the caret has left the name.
fn query<'a>(edit: &'a TextEdit, m: &Mention) -> Option<&'a str> {
    let t = &edit.text;
    if !t.get(m.at..)?.starts_with('@') {
        return None;
    }
    let q = t.get(m.at + 1..edit.focus)?;
    (!q.contains(char::is_whitespace)).then_some(q)
}

/// The roles that start with `q`, whatever its case.
fn choices(t: &Thread, q: &str) -> Vec<String> {
    let q = q.to_lowercase();
    // With no nav read yet, the console's own list of roles stands in (t-1155).
    t.nav
        .as_ref()
        .map(|n| Names::of(n).roles)
        .unwrap_or_else(|| t.roster.clone())
        .into_iter()
        .filter(|r| r.to_lowercase().starts_with(&q))
        .collect()
}

/// Where the `@` of the open list stands.
pub(super) fn opened_at(t: &Thread) -> Option<usize> {
    t.mention.map(|m| m.at)
}

/// Follows a change of the draft: a typed `@` that starts a name opens the list, and the list
/// closes once the caret is out of the name.
pub(super) fn follow(t: &mut Thread, before: &str) {
    let edit = &t.draft;
    // A typed `@` is the one character just before the caret that the text gained: the rest is
    // what `before` held outside a selection the `@` replaced, or all of it.
    let typed = before != edit.text
        && edit.range().0 == edit.range().1
        && edit.text[..edit.focus].ends_with('@')
        && before.starts_with(&edit.text[..edit.focus - 1])
        && before.ends_with(&edit.text[edit.focus..])
        && before.len() >= edit.text.len() - 1
        && !edit.text[..edit.focus - 1]
            .chars()
            .next_back()
            .is_some_and(rich::joins_name);
    t.mention = match (t.mention, typed) {
        (None, true) => Some(Mention {
            at: edit.focus - 1,
            marked: 0,
        }),
        // A paste into the name is not a name typed: the list closes, and no pill follows.
        (Some(m), _)
            if query(edit, &m).is_some()
                && edit.text.chars().count().abs_diff(before.chars().count()) <= 1 =>
        {
            Some(m)
        }
        _ => None,
    };
}

/// Keeps the draft after text was put in as it stands (a paste): the list closes, and nothing in
/// the text is read as typed.
pub(in crate::ui) fn pasted(st: &mut State, id: u64) {
    close(st, id);
    if let Some(t) = find(st, id) {
        t.before = t.draft.text.clone();
    }
    keep_draft(st, id);
}

/// Closes the list. Text put in by a paste is not typed, even one character of it, so a name it
/// joins is not one typed from the `@`.
pub(in crate::ui) fn close(st: &mut State, id: u64) {
    if let Some(t) = find(st, id) {
        t.mention = None;
    }
}

/// The @ control: types `@` and opens the list.
pub(in crate::ui) fn open(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    // After a name the thread would not read `@role` as a mention: a space goes first.
    let (start, _) = t.draft.range();
    let joined = t.draft.text[..start]
        .chars()
        .next_back()
        .is_some_and(rich::joins_name);
    if joined {
        t.draft.insert_user(" ");
        // The list follows one character gained: the space is not part of it.
        t.before = t.draft.text.clone();
    }
    t.draft.insert_user("@");
    t.mention = Some(Mention {
        at: t.draft.focus - 1,
        marked: 0,
    });
    keep_draft(st, id);
}

/// Writes `role` over the `@` and what follows it, as a pill and a space.
fn pick(st: &mut State, id: u64, role: &str) {
    let Some(t) = find(st, id) else {
        return;
    };
    let Some(m) = t.mention.take() else {
        return;
    };
    let token = format!("@{role}");
    // The name the caret is in is replaced whole, not only up to the caret.
    let tail = t.draft.text[t.draft.focus.max(m.at + 1)..]
        .chars()
        .take_while(|&c| rich::name_char(c))
        .map(char::len_utf8)
        .sum::<usize>();
    let end = t.draft.focus.max(m.at + 1) + tail;
    if !t.draft.is_rich() {
        // The iPhone's box holds plain text: the role goes in as `@role `.
        t.draft.set_selection(m.at, end);
        t.draft.insert(&format!("{token} "));
        keep_draft(st, id);
        return;
    }
    t.draft.undo_group(|e| {
        e.set_selection(m.at, end);
        e.insert(&format!("{token} "));
        e.replace_with_pill(m.at..m.at + token.len(), role, &token);
        e.set_caret(m.at + token.len() + 1);
    });
    keep_draft(st, id);
}

/// A key while the list is open: Escape closes it, Up and Down move the mark, Return and Tab pick
/// the marked role. Returns whether the key was the list's.
pub(in crate::ui) fn key(st: &mut State, id: u64, ev: &KeyEvent) -> bool {
    let Some(t) = find(st, id) else {
        return false;
    };
    let Some(mut m) = t.mention else {
        return false;
    };
    let mods = ev.mods;
    if mods.cmd || mods.alt || mods.ctrl || (mods.shift && ev.key != Key::Tab) {
        return false;
    }
    let rows = query(&t.draft, &m)
        .map(|q| choices(t, q))
        .unwrap_or_default();
    let n = rows.len();
    m.marked = m.marked.min(n.saturating_sub(1));
    match ev.key {
        Key::Escape => t.mention = None,
        Key::Down if n > 0 => t.mention = Some(Mention { marked: (m.marked + 1) % n, ..m }),
        Key::Up if n > 0 => t.mention = Some(Mention { marked: (m.marked + n - 1) % n, ..m }),
        Key::Enter | Key::Tab if !mods.shift => match rows.get(m.marked) {
            Some(role) => {
                let role = role.clone();
                pick(st, id, &role);
            }
            None => t.mention = None,
        },
        _ => return false,
    }
    true
}

/// The list above the box: one row per role, the marked one shaded.
pub(super) fn panel(t: &Thread, k: &Kit) -> Option<rune::El> {
    let m = t.mention?;
    let q = query(&t.draft, &m)?;
    let rows = choices(t, q);
    let id = t.id;
    let mut out = rune::col()
        .key("reply-panel")
        // A pick leaves the caret in the box, so typing goes on after it.
        .preserve_focus_on_press(true)
        .w_full()
        .py(4.0)
        .radius(10.0)
        .fill(k.c.bg_deep)
        .border(1.0, k.c.border_muted);
    if rows.is_empty() {
        return Some(
            out.child(
                text("No role by that name")
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .px(12.0)
                    .py(6.0),
            ),
        );
    }
    let marked = m.marked.min(rows.len() - 1);
    for (i, role) in rows.into_iter().enumerate() {
        let shown = home::name(&role);
        let mut line = row()
            .key(format!("reply-choice-{role}"))
            .w_full()
            .px(12.0)
            .py(6.0)
            .center_y()
            .role("button")
            .label(shown.clone())
            .on_press(move |st: &mut State| pick(st, id, &role))
            .child(text(shown).font(k.ty.ui).color(k.c.text_base).grow(1.0));
        if i == marked {
            line = line.fill(k.c.bg_base);
        }
        out = out.child(line);
    }
    Some(out.child(el().h(0.0)))
}
