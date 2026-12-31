//! Draft persistence, keyboard and paste handling for the Mac box.

use super::*;

/// The pills of a kept draft, kept beside it with the Markdown they belong to (app.md, The box on
/// the Mac): a name pasted as text and a pick are the same Markdown.
type Kept = (String, Vec<(usize, usize, String)>);

/// Keeps the pills of the draft at `key`, whose Markdown is `words`, or drops them.
pub(crate) fn keep_pills(
    st: &mut State,
    key: &str,
    words: &str,
    pills: Vec<(usize, usize, String)>,
) {
    let key = format!("{key}:pills");
    if pills.is_empty() {
        st.unset(&key);
    } else {
        st.put(&key, &(words, pills));
    }
}

/// The draft kept at `key` as `words`: the Mac's box with the pills kept for those words.
pub(crate) fn restore(st: &State, key: &str, words: &str, phone: bool) -> TextEdit {
    let kept = crate::prefs::get::<Kept>(&st.prefs, &format!("{key}:pills"));
    let pills = kept.filter(|(w, _)| w == words).map(|(_, p)| p);
    rich::restore_pills(words, phone, pills.as_deref().unwrap_or_default())
}
/// The keys a box's parts are drawn under: the reply's or the new-thread box's.
pub(super) fn prefix(to: Target) -> &'static str {
    match to {
        Target::Reply(_) => "reply",
        Target::NewThread => "compose",
    }
}

/// The text field's key, which the link popover is anchored to.
pub(super) fn field_key(to: Target) -> &'static str {
    match to {
        Target::Reply(_) => "reply",
        Target::NewThread => "compose-text",
    }
}

pub(super) fn send_key(to: Target) -> &'static str {
    match to {
        Target::Reply(_) => "send",
        Target::NewThread => "compose-send",
    }
}

/// The box's text, while its screen is open.
pub(super) fn edit(st: &mut State, to: Target) -> Option<&mut TextEdit> {
    match to {
        Target::Reply(id) => Some(thread::draft(st, id)),
        Target::NewThread => channel::draft(st),
    }
}

/// Keeps the draft after a change made here, as a keystroke's change is kept.
pub(super) fn changed(st: &mut State, to: Target) {
    match to {
        Target::Reply(id) => thread::keep_draft(st, id),
        Target::NewThread => channel::changed(st),
    }
}

/// Keeps the draft after text put in as it stands: Markdown in it is not converted as typed.
pub(super) fn pasted(st: &mut State, to: Target) {
    match to {
        Target::Reply(id) => thread::mention::pasted(st, id),
        Target::NewThread => channel::pasted(st),
    }
}

pub(super) fn send(st: &mut State, to: Target) {
    match to {
        Target::Reply(id) => thread::send(st, id),
        Target::NewThread => channel::send(st),
    }
}
/// The box's keys, read before the field's: the formatting shortcuts, Tab, Return, and Backspace
/// at a list or quote mark.
pub(crate) fn key(st: &mut State, to: Target, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if st.device.phone {
        return phone_key(st, to, ev);
    }
    // Command-Shift-V is not Rune's paste: the field never sees it. The box reads the clipboard
    // itself, once per press, and puts its text in as it stands: no Markdown, link or style is
    // read from it, and a clipboard with no text puts in nothing.
    let m = ev.mods;
    let v = match &ev.key {
        Key::Command(c) => c.eq_ignore_ascii_case(&'v'),
        Key::Text(t) => t.eq_ignore_ascii_case("v"),
        _ => false,
    };
    if v && m.cmd && m.shift && !m.alt && !m.ctrl {
        tx.read_clipboard(move |st: &mut State, c, _| {
            if st.device.phone || c.text().is_empty() {
                return;
            }
            if let Some(edit) = edit(st, to) {
                edit.insert(c.text());
                pasted(st, to);
            }
        });
        return true;
    }
    if let Target::Reply(id) = to
        && thread::mention::key(st, id, ev, tx)
    {
        return true;
    }
    // Escape cancels an edit, once the role list above has taken its own.
    if ev.key == Key::Escape
        && let Target::Reply(id) = to
        && thread::edit::escape(st, id)
    {
        return true;
    }
    if let Some(f) = Format::of(ev) {
        format(st, to, f, tx);
        return true;
    }
    let formatting = st.formatting;
    let Some(edit) = edit(st, to) else {
        return false;
    };
    match rich::tab(edit, ev) {
        Some(Tab::Edit) => return false,
        Some(Tab::Forward) => {
            tx.focus(send_key(to), true);
            return true;
        }
        Some(Tab::Back) => {
            // Back through the controls: the formatting row's last, or the box's first.
            let p = prefix(to);
            match formatting {
                true => tx.focus(format!("{p}-fmt-code-block"), true),
                false => tx.focus("attach", true),
            }
            return true;
        }
        None => {}
    }
    let m = ev.mods;
    if m.cmd || m.alt || m.ctrl {
        return false;
    }
    match ev.key {
        Key::Backspace if lines::backspace(edit) => {}
        Key::Enter if !m.shift => {
            send(st, to);
            return true;
        }
        // Shift-Return, the new-line key: continues or ends a list or quote (app.md).
        Key::Enter => lines::new_line(edit, m),
        _ => return false,
    }
    changed(st, to);
    true
}

/// The iPhone box's keys: the keyboard's Return and Backspace on a list or quote line of the
/// plain text (app.md, Lists and quotes). Send is the button, so Return is the new-line key.
pub(super) fn phone_key(st: &mut State, to: Target, ev: &KeyEvent) -> bool {
    let m = ev.mods;
    if m.cmd || m.alt || m.ctrl || m.shift {
        return false;
    }
    let Some(edit) = edit(st, to) else {
        return false;
    };
    let done = match ev.key {
        Key::Enter => lines::plain_new_line(edit),
        Key::Backspace => lines::plain_backspace(edit),
        _ => false,
    };
    if done {
        changed(st, to);
    }
    done
}

/// A paste into the box on the Mac: a URL over a selection links it, and Markdown copied as
/// plain text is read into the box's formatting.
pub(crate) fn paste(st: &mut State, to: Target, c: &rune::ClipboardContent) -> bool {
    if st.device.phone || c.text().is_empty() {
        return false;
    }
    if let Target::Reply(id) = to {
        // Rune inserts a plain paste itself, so the list closes before either way.
        thread::mention::close(st, id);
    }
    let Some(edit) = edit(st, to) else {
        return false;
    };
    // No roles: a pasted name stays plain text and tags nobody (console-api.md).
    let mut taken = rich::paste_url(edit, c.text())
        || (!c.is_rich() && rich::paste_markdown(edit, c.text(), &[]));
    if !taken && c.image().is_none() && c.files().is_empty() {
        // What Rune would do with the paste, done here so that it is read as a paste: left to
        // Rune, a single `@` reaches the draft as a typed one and opens the role list.
        match c.html() {
            Some(html) if edit.is_rich() => {
                match c.has_own_pills() {
                    true => edit.paste_html_with_pills(html, c.text()),
                    false => edit.paste_html(html, c.text()),
                };
                taken = true;
            }
            _ if c.has_plain() => {
                edit.paste(c.text());
                taken = true;
            }
            _ => {}
        }
    }
    if taken {
        pasted(st, to);
    }
    taken
}

/// The link form, kept while the popover is open.
pub(super) fn link(st: &mut State) -> &mut LinkForm {
    &mut st
        .link
        .get_or_insert_with(|| (Target::NewThread, LinkForm::default()))
        .1
}

pub(super) fn close(st: &mut State, tx: &mut Tx) {
    if let Some((to, _)) = st.link.take() {
        tx.focus(field_key(to), true);
    }
}

pub(super) fn apply(st: &mut State, tx: &mut Tx) {
    let Some((to, form)) = st.link.clone() else {
        return;
    };
    if let Some(edit) = edit(st, to) {
        rich::apply_link(edit, &form);
        changed(st, to);
    }
    close(st, tx);
}

pub(super) fn remove(st: &mut State, tx: &mut Tx) {
    let Some((to, form)) = st.link.clone() else {
        return;
    };
    if let Some(edit) = edit(st, to) {
        rich::remove_link(edit, &form);
        changed(st, to);
    }
    close(st, tx);
}
