//! The role list of a reply on the Mac (app.md, The box on the Mac): `@`, typed or pressed in
//! the controls row, opens the roles the nav names above the box, narrowed as letters of an id
//! or a display name are typed. Up and Down move the mark, Return or Tab picks it, Escape closes.
//! A pick is a pill, and the pills in the box are the tags the reply is sent with. The iPhone's
//! box holds plain text, so it remembers the names picked or typed there, which are its tags.
//! `/` opens the skills pack in the same list, with the same keys and picks: those are the skills
//! the reply is sent with (`skills.rs`).

use rune::{Key, KeyEvent, TextEdit, Tx, el};
use rune_kit::Kit;

use super::{Read, Thread, edit, find, keep_draft};
use crate::ui::compose::{self, ALL, Mark, Names};
use crate::ui::display_names::{self, Display, Typed};
use crate::ui::{State, home, links, rich, skills};

/// An open list: the `@` or `/` that opened it, where that stands, and the row marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mention {
    sign: char,
    at: usize,
    marked: Mark,
}

/// The names picked or typed in the plain box: each in lower case with its `@` or `/`, and where
/// that stands in `of`, the reply as last read. Its pills, which it has as plain text.
#[derive(Default)]
pub(super) struct Picks {
    held: Vec<(usize, String)>,
    of: String,
}

impl Picks {
    /// Those kept with the draft at `draft`, whose words are `of`.
    pub(super) fn kept(st: &State, draft: &str, of: &str) -> Picks {
        Picks {
            held: crate::prefs::get(&st.prefs, &picked_key(draft)).unwrap_or_default(),
            of: of.to_owned(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.held.clear();
    }

    /// Moves each name to where `draft` now has it. One the change touched, or that no longer
    /// stands whole, is unpicked: another written the same is not it.
    fn follow(&mut self, draft: &TextEdit, ids: &[String], names: &Display) {
        let text = draft.text.as_str();
        if self.of != text {
            // The change ends at the caret, which tells which of two like names it took.
            let (head, tail) = text.split_at_checked(draft.focus).unwrap_or((text, ""));
            let (start, old_end, new_end) = match self.of.strip_suffix(tail) {
                Some(old) => compose::diff(old, head),
                None => compose::diff(&self.of, text),
            };
            self.held.retain_mut(|(at, name)| {
                if *at + name.len() <= start {
                    return true;
                }
                let after = *at >= old_end;
                if after {
                    *at = *at - old_end + new_end;
                }
                after
            });
            self.of = text.to_owned();
        }
        self.held.retain(|(at, name)| {
            // A name the matcher settles, a word of a display name included, is a name here too.
            let skill = name.starts_with('/');
            let named = !skill
                && display_names::is_named(name.strip_prefix('@').unwrap_or(name), ids, names);
            let end = at + name.len();
            text.get(*at..end)
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
                && match skill {
                    true => skills::ends(&text[end..]),
                    false => !text[end..]
                        .chars()
                        .next()
                        .is_some_and(|c| display_names::runs_on(c, named)),
                }
        });
    }

    /// Takes `name`, written at `at` of `draft`, as picked.
    fn add(&mut self, draft: &TextEdit, at: usize, name: &str, ids: &[String], names: &Display) {
        self.follow(draft, ids, names);
        self.held.push((at, name.to_lowercase()));
    }
}

/// Once a read identifies Direct, turn earlier picks of other roles back into text.
pub(super) fn direct_read(t: &mut Thread, role: &str) {
    let marks: Vec<_> = t
        .draft
        .pills()
        .filter(|(_, id)| *id != role && !id.starts_with('/'))
        .map(|(range, id)| (range, id.to_owned()))
        .collect();
    let (anchor, focus) = (t.draft.anchor, t.draft.focus);
    for (range, id) in marks {
        t.draft.set_selection(range.start, range.end);
        t.draft.remove_mark(&rune::Mark::Pill(id));
    }
    t.draft.set_selection(anchor, focus);
}

/// The roles a reply can name: the nav's, else, with no nav read yet, the console's own list
/// (t-1155).
fn roles(t: &Thread) -> Vec<String> {
    let roles = t
        .nav
        .as_ref()
        .map(|n| Names::of(n).roles)
        .unwrap_or_else(|| t.roster.clone());
    offered(t, roles)
}

/// Direct replies offer only their own role; other threads also offer "all".
pub(super) fn offered(t: &Thread, roles: Vec<String>) -> Vec<String> {
    match &t.read {
        Read::Ready(thread) if thread.direct_role().is_some() => roles
            .into_iter()
            .filter(|role| Some(role.as_str()) == thread.direct_role())
            .collect(),
        _ => compose::with_all(roles),
    }
}

fn names(t: &Thread) -> Display {
    t.nav
        .as_ref()
        .map(|n| n.display_names())
        .unwrap_or_default()
}

/// What is typed after the list's `@` or `/`, up to the caret; `None` once the caret has left the name.
fn query<'a>(t: &'a Thread, m: &Mention) -> Option<&'a str> {
    let edit = &t.draft;
    if !edit.text.get(m.at..)?.starts_with(m.sign) {
        return None;
    }
    let q = edit.text.get(m.at + 1..edit.focus)?;
    match m.sign {
        '/' => skills::open(q),
        _ => display_names::open(q, &roles(t), &names(t)),
    }
    .then_some(q)
}

/// A row of the list: the id its pill holds (a role's, or a skill's `/<name>`), what it reads,
/// and what a skill is for.
struct Choice {
    id: String,
    shown: String,
    detail: Option<String>,
}

/// The roles whose id or display name starts with `q`, whatever its case; for `/`, the skills it
/// narrows the pack to.
fn choices(t: &Thread, m: &Mention, q: &str) -> Vec<Choice> {
    if m.sign == '/' {
        return skills::choices(q)
            .into_iter()
            .map(|s| Choice {
                id: format!("/{}", s.name),
                shown: s.name,
                detail: Some(s.description),
            })
            .collect();
    }
    let names = names(t);
    roles(t)
        .into_iter()
        .filter(|r| display_names::listed(r, &names, q))
        .map(|r| Choice {
            shown: home::name(&r),
            id: r,
            detail: None,
        })
        .collect()
}

/// Where the `@` of the open list of roles stands.
pub(super) fn opened_at(t: &Thread) -> Option<usize> {
    t.mention.filter(|m| m.sign == '@').map(|m| m.at)
}

/// Whether the list open is the skills'.
pub(super) fn of_skills(t: &Thread) -> bool {
    t.mention.is_some_and(|m| m.sign == '/')
}

/// Follows a change of the draft: a typed `@` or `/` that starts a name opens the list, and the
/// list closes once the caret is out of the name.
pub(super) fn follow(t: &mut Thread, before: &str) {
    let edit = &t.draft;
    let sign = edit.text[..edit.focus]
        .chars()
        .next_back()
        .filter(|c| matches!(c, '@' | '/'));
    // A typed `@` or `/` is the one character just before the caret that the text gained: the rest is
    // what `before` held outside a selection it replaced, or all of it.
    let typed = before != edit.text
        && edit.range().0 == edit.range().1
        && sign.is_some()
        && before.starts_with(&edit.text[..edit.focus - 1])
        && before.ends_with(&edit.text[edit.focus..])
        && before.len() >= edit.text.len() - 1
        && match sign {
            // An edit of a sent post changes no skills.
            Some('/') => t.editing.is_none() && skills::opens(edit, edit.focus - 1),
            _ => !edit.text[..edit.focus - 1]
                .chars()
                .next_back()
                .is_some_and(rich::joins_name),
        };
    // A paste into the name is not a name typed: the list closes, and no pill follows.
    let pasted = edit.text.chars().count().abs_diff(before.chars().count()) > 1;
    // A skill's name is whole at a space, not at a letter that no skill goes on with.
    let runs_on =
        edit.text.len() > before.len() && !edit.text[..edit.focus].ends_with(char::is_whitespace);
    let at = edit.focus;
    t.mention = match (t.mention, typed) {
        (None, true) => Some(Mention {
            sign: sign.unwrap_or('@'),
            at: at - 1,
            marked: Mark::default(),
        }),
        (Some(m), _) if !pasted && query(t, &m).is_some() => Some(m),
        // The caret has left the name: a role whose name is whole there is picked.
        (Some(m), _) if !pasted => {
            if m.sign == '@' || !runs_on {
                settle(t, m);
            }
            None
        }
        _ => None,
    };
}

/// Picks the role or skill named whole at the list's `@` or `/`.
fn settle(t: &mut Thread, m: Mention) {
    let at = m.at;
    if m.sign == '/' {
        return settle_skill(t, at);
    }
    let (roles, names) = (roles(t), names(t));
    if t.draft.is_rich() {
        rich::settle(&mut t.draft, at, &roles, &names);
        return;
    }
    let text = &t.draft.text;
    let Some(word) = text.get(at..).and_then(|w| w.strip_prefix('@')) else {
        return;
    };
    let word = word.split('\n').next().unwrap_or(word);
    if t.editing.is_none()
        && let Typed::Role(m) = display_names::typed(word, &roles, &names, true, true)
    {
        t.picked
            .add(&t.draft, at, &text[at..at + 1 + m.len], &roles, &names);
    }
}

fn settle_skill(t: &mut Thread, at: usize) {
    let Some(rest) = t.draft.text.get(at..).and_then(|w| w.strip_prefix('/')) else {
        return;
    };
    let Some(name) = skills::named(rest).filter(|_| skills::counts(&t.draft, at)) else {
        return;
    };
    if t.draft.is_rich() {
        rich::skill_pill(&mut t.draft, at, &name);
    } else {
        let (roles, names) = (roles(t), names(t));
        t.picked
            .add(&t.draft, at, &format!("/{name}"), &roles, &names);
    }
}

/// The unfinished typed name kept beside a reply draft.
pub(super) fn unfinished_key(draft: &str) -> String {
    format!("{draft}:unfinished")
}

pub(super) fn unfinished(t: &Thread) -> Option<(usize, String)> {
    let m = t.mention?;
    (t.draft.focus == t.draft.text.len() && t.draft.text.get(m.at..)?.starts_with(m.sign))
        .then(|| (m.at, t.draft.text.clone()))
}

pub(super) fn restored(st: &State, key: &str, draft: &TextEdit) -> Option<Mention> {
    let (at, text): (usize, String) = crate::prefs::get(&st.prefs, &unfinished_key(key))?;
    let sign = compose::unfinished_sign(&text, at)?;
    (text == draft.text).then_some(Mention {
        sign,
        at,
        marked: Mark::default(),
    })
}

/// Where the names picked in the plain box of the draft kept at `draft` are kept.
pub(super) fn picked_key(draft: &str) -> String {
    format!("{draft}:picked")
}

/// Unpicks each name the draft no longer holds where it was picked. Returns the rest, to keep
/// with the draft.
pub(super) fn keep_picked(t: &mut Thread) -> Vec<(usize, String)> {
    let (roles, names) = (roles(t), names(t));
    t.picked.follow(&t.draft, &roles, &names);
    t.picked.held.sort();
    t.picked.held.dedup();
    t.picked.held.clone()
}

/// The roles the reply is sent to: the Mac box's pills, or each name picked in the plain box
/// that the reply still mentions, read with the nav's names of now (D-1448-1).
pub(super) fn tags(t: &mut Thread) -> Vec<String> {
    let (roles, names) = (roles(t), names(t));
    let picked = t.picked.held.clone();
    let allowed = match &t.read {
        Read::Ready(thread) => thread.direct_role().map(str::to_owned),
        _ => None,
    };
    let draft = edit::reply_draft(t);
    draft_tags(draft, &roles, &names, &picked, allowed.as_deref())
}

/// The skills the reply is sent with, each once: the Mac box's pills, or each `/name` picked in
/// the plain box that the reply still holds outside code and links.
pub(super) fn sent_skills(t: &mut Thread) -> Vec<String> {
    let picked = t.picked.held.clone();
    let draft = edit::reply_draft(t);
    if draft.is_rich() {
        return rich::skills(draft);
    }
    let places = links::skills(&draft.text);
    let mut out: Vec<String> = Vec::new();
    for (at, name) in picked.iter().filter(|(at, _)| places.contains(at)) {
        let Some(typed) = draft
            .text
            .get(at + 1..at + name.len())
            .filter(|s| name.starts_with('/') && s.eq_ignore_ascii_case(&name[1..]))
        else {
            continue;
        };
        // As the pack writes it; a skill gone from it is the server's to refuse.
        let name = skills::named(typed).unwrap_or_else(|| typed.to_owned());
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Tags in the visible reply draft, without changing it while drawing.
pub(super) fn visible_tags(t: &Thread) -> Vec<String> {
    let allowed = match &t.read {
        Read::Ready(thread) => thread.direct_role(),
        _ => None,
    };
    draft_tags(&t.draft, &roles(t), &names(t), &t.picked.held, allowed)
}

fn draft_tags(
    draft: &TextEdit,
    roles: &[String],
    names: &Display,
    picked: &[(usize, String)],
    allowed: Option<&str>,
) -> Vec<String> {
    if draft.is_rich() {
        return rich::tags(draft)
            .into_iter()
            .filter(|role| allowed.is_none_or(|own| role == own))
            .collect();
    }
    let text = &draft.text;
    let mut tags: Vec<String> = Vec::new();
    for at in links::mentions(text) {
        if let Some(m) = display_names::longest(&text[at + 1..], roles, names, true)
            && picked.contains(&(at, text[at..at + 1 + m.len].to_lowercase()))
            && !tags.iter().any(|r| r == m.id)
        {
            tags.push(m.id.to_owned());
        }
    }
    tags
}

/// Picks the name whole at the open list's `@` or `/`, and closes the list: the draft is being
/// sent.
pub(super) fn finish(t: &mut Thread) {
    if let Some(m) = t.mention.take() {
        settle(t, m);
    }
}

/// Closes the list once the `@` it opened at is a pill.
pub(super) fn picked(t: &mut Thread) {
    let done = t
        .mention
        .is_some_and(|m| t.draft.pills().any(|(r, _)| r.start == m.at));
    if done {
        t.mention = None;
    }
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
        sign: '@',
        at: t.draft.focus - 1,
        marked: Mark::default(),
    });
    keep_draft(st, id);
}

/// Writes `picked`, a row's id, over the `@` or `/` and what follows it, as a pill and a space.
fn pick(st: &mut State, id: u64, picked: &str) {
    let Some(t) = find(st, id) else {
        return;
    };
    let Some(m) = t.mention.take() else {
        return;
    };
    let token = match m.sign {
        '/' => picked.to_owned(),
        _ => display_names::mention(picked, &names(t)),
    };
    // The name the caret is in is replaced whole, not only up to the caret.
    let tail = t.draft.text[t.draft.focus.max(m.at + 1)..]
        .chars()
        .take_while(|&c| rich::name_char(c))
        .map(char::len_utf8)
        .sum::<usize>();
    let end = t.draft.focus.max(m.at + 1) + tail;
    if !t.draft.is_rich() {
        // The iPhone's box holds plain text: the role goes in as `@<name> `, and the send
        // writes its id (D-1448-1); a skill as `/<name> `.
        t.draft.set_selection(m.at, end);
        t.draft.insert(&format!("{token} "));
        if t.editing.is_none() {
            let (roles, names) = (roles(t), names(t));
            t.picked.add(&t.draft, m.at, &token, &roles, &names);
        }
        keep_draft(st, id);
        return;
    }
    t.draft.undo_group(|e| {
        e.set_selection(m.at, end);
        e.insert(&format!("{token} "));
        e.replace_with_pill(m.at..m.at + token.len(), picked, &token);
        e.set_caret(m.at + token.len() + 1);
    });
    keep_draft(st, id);
}

/// A key while the list is open: Escape closes it, Up and Down move the mark, Return and Tab pick
/// the marked row. Returns whether the key was the list's.
pub(in crate::ui) fn key(st: &mut State, id: u64, ev: &KeyEvent, tx: &mut Tx) -> bool {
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
    let q = query(t, &m).unwrap_or_default().to_owned();
    let rows = query(t, &m).map(|q| choices(t, &m, q)).unwrap_or_default();
    let n = rows.len();
    // The pack read since has no skill by this name: the list is closed.
    if m.sign == '/' && n == 0 && !skills::loading() {
        t.mention = None;
        return false;
    }
    let all = rows.iter().position(|r| r.id == ALL);
    match ev.key {
        Key::Escape => t.mention = None,
        Key::Down | Key::Up if n > 0 => {
            m.marked = m.marked.step(ev.key == Key::Down, &q, all, n);
            t.mention = Some(m);
            if m.sign == '/' {
                tx.scroll_into_view(row_key(&rows[m.marked.row(&q, all, n)].id));
            }
        }
        Key::Enter | Key::Tab if !mods.shift => match rows.get(m.marked.row(&q, all, n)) {
            Some(row) => pick(st, id, &row.id),
            None => t.mention = None,
        },
        _ => return false,
    }
    if matches!(ev.key, Key::Escape) || (matches!(ev.key, Key::Enter | Key::Tab) && rows.is_empty())
    {
        let key = draft_key_for_mention(st, id);
        if let Some(key) = key {
            st.unset(&key);
        }
    }
    true
}

fn draft_key_for_mention(st: &mut State, id: u64) -> Option<String> {
    find(st, id).map(|t| unfinished_key(&super::draft_key(&t.origin, id)))
}

fn row_key(id: &str) -> String {
    format!("reply-choice-{}", id.trim_start_matches('/'))
}

/// The list above the box: one row per role or skill, the marked one shaded.
pub(super) fn panel(t: &Thread, k: &Kit) -> Option<rune::El> {
    let m = t.mention?;
    let q = query(t, &m)?;
    let rows = choices(t, &m, q);
    let id = t.id;
    let list = compose::list("reply-panel", k);
    if rows.is_empty() {
        let none = match m.sign {
            '/' if skills::loading() => compose::LOADING_SKILLS,
            '/' => return None,
            _ => "No role by that name",
        };
        return Some(list.child(compose::list_note(none, k)));
    }
    let mut out = match m.sign {
        '/' => compose::scrolled(list),
        _ => list,
    };
    let all = rows.iter().position(|r| r.id == ALL);
    let marked = m.marked.row(q, all, rows.len());
    for (i, c) in rows.into_iter().enumerate() {
        let Choice {
            id: of,
            shown,
            detail,
        } = c;
        out = out.child(
            compose::list_row(row_key(&of), &shown, detail.as_deref(), i == marked, k)
                .on_press(move |st: &mut State| pick(st, id, &of)),
        );
    }
    Some(out.child(el().h(0.0)))
}
