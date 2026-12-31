//! The box on the Mac (app.md, "The box on the Mac"): one rounded box holding the formatting
//! row, the text and the controls row (+, Aa, emoji, @ and Send), with its keys, its paste rules
//! and the link popover (D-938-1). The text is `rich`'s; iPhone keeps its own box (`phone_box`).

use rune::prefs::Prefs;
use rune::{Cx, El, Icon, Key, KeyEvent, TextEdit, Tx, col, el, icon, row};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit, Placement, TextArea};
use rune_kit::{Popover, TextInput};

use super::attach::{self, Target};
use super::rich::{self, Format, LinkForm, Tab};
use super::{Device, State, channel, icons, lines, thread};

/// The prefs key that keeps whether the formatting row is shown.
const FORMATTING: &str = "box:formatting";

/// The pills of a kept draft, kept beside it with the Markdown they belong to (app.md, The box on
/// the Mac): a name pasted as text and a pick are the same Markdown.
type Kept = (String, Vec<(usize, usize, String)>);

/// Keeps the pills of the draft at `key`, whose Markdown is `words`, or drops them.
pub(super) fn keep_pills(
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
pub(super) fn restore(st: &State, key: &str, words: &str, phone: bool) -> TextEdit {
    let kept = crate::prefs::get::<Kept>(&st.prefs, &format!("{key}:pills"));
    let pills = kept.filter(|(w, _)| w == words).map(|(_, p)| p);
    rich::restore_pills(words, phone, pills.as_deref().unwrap_or_default())
}

/// The box's icons are this many points square, in an `icons::TARGET` point square.
const SIZE: f32 = 16.0;

/// The box's padding on every side.
const PAD: f32 = 2.0;

/// How far the controls row's ends sit in from the box's border: +'s glyph, centred in its
/// target, sits this far in from the left and the foot, and Send as far from the right and the
/// foot (app.md, The box on the Mac).
const INSET: f32 = PAD + (icons::TARGET - icons::GLYPH) / 2.0;

/// The box's corner radius. Send's is this less `INSET`, so the two corners are concentric.
const RADIUS: f32 = 22.0;

macro_rules! glyphs {
    ($($name:ident = $key:literal, $body:literal;)*) => {
        $(
            static $name: Icon = Icon::svg(
                $key,
                concat!(
                    r#"<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">"#,
                    $body,
                    "</svg>"
                ),
            );
        )*
    };
}

// The mock's own (`yard/docs/design/mocks/mac/mock-mac.html`, `IC`), and B, I and S drawn as
// strokes where the mock sets them as letters.
glyphs! {
    BOLD = "box-bold", r#"<path stroke-width="2.2" d="M4.5 3h4a2.5 2.5 0 0 1 0 5h-4zM4.5 8h4.8a2.5 2.5 0 0 1 0 5H4.5z"/>"#;
    ITALIC = "box-italic", r#"<path d="M7 3h5M4 13h5M9.5 3l-3 10"/>"#;
    STRIKE = "box-strike", r#"<path d="M11.5 4.5C11 3.6 9.8 3 8 3 6 3 4.7 4 4.7 5.5c0 3 6.8 2 6.8 5 0 1.5-1.4 2.5-3.5 2.5-1.9 0-3.2-.7-3.7-1.8M2.5 8h11"/>"#;
    LINK = "box-link", r#"<path d="M7 9a3 3 0 0 0 4.2.3l2-2a3 3 0 0 0-4.2-4.2l-.8.8M9 7a3 3 0 0 0-4.2-.3l-2 2a3 3 0 0 0 4.2 4.2l.8-.8"/>"#;
    NUMBERED = "box-numbered", r#"<path d="M7 4h7M7 8h7M7 12h7"/><path d="M2.5 3.2 3.5 2.6v3.2M2.3 9.6c.3-.6 1.7-.6 1.7.2 0 .6-1.7 1.4-1.7 2.2H4"/>"#;
    BULLETED = "box-bulleted", r#"<path d="M6 4h8M6 8h8M6 12h8"/><circle cx="2.8" cy="4" r=".6"/><circle cx="2.8" cy="8" r=".6"/><circle cx="2.8" cy="12" r=".6"/>"#;
    QUOTE = "box-quote", r#"<path d="M3 3v10M7 5h6M7 8h6M7 11h4"/>"#;
    CODE = "box-code", r#"<path d="M5.5 4.5 2 8l3.5 3.5M10.5 4.5 14 8l-3.5 3.5"/>"#;
    BLOCK = "box-block", r#"<rect x="2" y="2.5" width="12" height="11" rx="2"/><path d="M6 6.5 4.5 8 6 9.5M10 6.5 11.5 8 10 9.5"/>"#;
    AA = "box-aa", r#"<path d="M2 12 5 4l3 8M3.1 9.5h3.8M10.5 8.4c.4-.6 1-.9 1.7-.9 1 0 1.6.6 1.6 1.6V12M13.8 10c-1.8 0-3.3.3-3.3 1.2 0 .6.5.9 1.1.9 1.2 0 2.2-.7 2.2-1.9"/>"#;
    EMOJI = "box-emoji", r#"<circle cx="8" cy="8" r="6"/><path d="M5.5 9.5c.6 1 1.4 1.5 2.5 1.5s1.9-.5 2.5-1.5"/><circle cx="6" cy="6.5" r=".4"/><circle cx="10" cy="6.5" r=".4"/>"#;
    AT = "box-at", r#"<circle cx="8" cy="8" r="2.6"/><path d="M10.6 8v1c0 1.1.7 1.8 1.6 1.8s1.6-.9 1.6-2.8A5.8 5.8 0 1 0 11 13"/>"#;
}

impl Format {
    fn icon(self) -> &'static Icon {
        match self {
            Format::Bold => &BOLD,
            Format::Italic => &ITALIC,
            Format::Strike => &STRIKE,
            Format::Link => &LINK,
            Format::Numbered => &NUMBERED,
            Format::Bulleted => &BULLETED,
            Format::Quote => &QUOTE,
            Format::Code => &CODE,
            Format::CodeBlock => &BLOCK,
        }
    }

    /// The last of its group: a hairline follows it.
    fn ends_group(self) -> bool {
        matches!(
            self,
            Format::Strike | Format::Link | Format::Bulleted | Format::Quote
        )
    }

    fn slug(self) -> &'static str {
        match self {
            Format::Bold => "bold",
            Format::Italic => "italic",
            Format::Strike => "strike",
            Format::Link => "link",
            Format::Numbered => "numbered",
            Format::Bulleted => "bulleted",
            Format::Quote => "quote",
            Format::Code => "code",
            Format::CodeBlock => "code-block",
        }
    }
}

/// Whether the formatting row is shown: as Aa last left it, and shown at first.
pub(crate) fn kept(prefs: &Prefs) -> bool {
    crate::prefs::get::<bool>(prefs, FORMATTING).unwrap_or(true)
}

/// The keys a box's parts are drawn under: the reply's or the new-thread box's.
fn prefix(to: Target) -> &'static str {
    match to {
        Target::Reply(_) => "reply",
        Target::NewThread => "compose",
    }
}

/// The text field's key, which the link popover is anchored to.
fn field_key(to: Target) -> &'static str {
    match to {
        Target::Reply(_) => "reply",
        Target::NewThread => "compose-text",
    }
}

fn send_key(to: Target) -> &'static str {
    match to {
        Target::Reply(_) => "send",
        Target::NewThread => "compose-send",
    }
}

/// The box's text, while its screen is open.
fn edit(st: &mut State, to: Target) -> Option<&mut TextEdit> {
    match to {
        Target::Reply(id) => Some(thread::draft(st, id)),
        Target::NewThread => channel::draft(st),
    }
}

/// Keeps the draft after a change made here, as a keystroke's change is kept.
fn changed(st: &mut State, to: Target) {
    match to {
        Target::Reply(id) => thread::keep_draft(st, id),
        Target::NewThread => channel::changed(st),
    }
}

pub(super) fn insert_emoji(st: &mut State, to: Target, emoji: &str, tx: &mut Tx) {
    if let Some(edit) = edit(st, to) {
        edit.insert(emoji);
        pasted(st, to);
    }
    tx.focus(field_key(to), true);
}

/// Keeps the draft after text put in as it stands: Markdown in it is not converted as typed.
fn pasted(st: &mut State, to: Target) {
    match to {
        Target::Reply(id) => thread::mention::pasted(st, id),
        Target::NewThread => channel::pasted(st),
    }
}

fn send(st: &mut State, to: Target) {
    match to {
        Target::Reply(id) => thread::send(st, id),
        Target::NewThread => channel::send(st),
    }
}

/// The parts the screen builds: the field, Send, and whether it is sending.
pub(crate) struct Parts<'a> {
    pub(crate) to: Target,
    pub(crate) edit: &'a TextEdit,
    pub(crate) field: El,
    pub(crate) send: El,
    pub(crate) sending: bool,
    /// Whether + is on: not while the box edits a post, whose files stay as they are.
    pub(crate) attach: bool,
    /// The model and effort picker, just before Send.
    pub(crate) picker: Option<El>,
}

/// The tallest the field grows, as a share of the window's height (app.md, The box on the Mac).
const TALLEST: f32 = 0.4;

/// The field drawn plain inside the box, its keys read first. The new-thread box reads them in
/// its own preview (`channel`), after its `@` panel. It grows with its text up to 40% of the
/// window's height, then scrolls; the caller gives its fewest lines.
pub(crate) fn area(field: TextArea, to: Target, lines: usize, device: &Device) -> TextArea {
    let mut field = field.plain().auto_grow(lines, 1000);
    // The cap is on the text inside the field's padding of 8 points a side. The window's size
    // is known once it has been drawn.
    if device.pane[1] > 0.0 {
        field = field.max_height(device.pane[1] * TALLEST - 16.0);
    }
    match to {
        Target::Reply(_) => field
            .on_key_preview(move |st: &mut State, ev: &KeyEvent, tx: &mut Tx| key(st, to, ev, tx)),
        Target::NewThread => field,
    }
}

/// One glyph control in the box.
fn glyph(svg: &'static Icon, name: &str) -> IconButton {
    IconButton::from_el_with(move |ink| icon(svg, SIZE).color(ink))
        .variant(IconButtonVariant::Ghost)
        .side(icons::TARGET)
        .label(name)
}

fn hairline(k: &Kit) -> El {
    el().w(1.0).h(16.0).fill(k.c.border_muted).a11y_hidden()
}

/// The box: the formatting row while shown, the field, and the controls row.
pub(crate) fn view(parts: Parts, device: &Device, k: &Kit) -> El {
    let Parts {
        to,
        edit,
        field,
        send,
        sending,
        attach,
        picker,
    } = parts;
    let p = prefix(to);
    let mut out = col()
        .key(format!("{p}-rich"))
        .w_full()
        .radius(RADIUS)
        .border(1.0, k.c.border_muted)
        .fill(k.c.bg_base)
        .px(PAD)
        .py(PAD);
    if device.formatting {
        let mut fmt = row()
            .key(format!("{p}-formatting"))
            .w_full()
            .flex_wrap()
            .gap(0.0)
            .items_center();
        for f in Format::ALL {
            let name = f.name();
            let button = glyph(f.icon(), name)
                .help(format!("{name} ({})", f.keys()))
                .pressed(f.active(edit))
                .disabled(sending)
                .on_press(move |st: &mut State, tx: &mut Tx| format(st, to, f, tx))
                .build(k)
                .key(format!("{p}-fmt-{}", f.slug()));
            fmt = fmt.child(button);
            if f.ends_group() {
                fmt = fmt.child(hairline(k));
            }
        }
        out = out.child(fmt);
    }
    let shown = device.formatting;
    let controls = row()
        .key(format!("{p}-controls"))
        .w_full()
        .flex_wrap()
        .items_end()
        .child(attach::button(to, sending || !attach, k))
        .child(
            glyph(&AA, "Show formatting")
                .help("Show formatting")
                .pressed(shown)
                .on_press(move |st: &mut State| {
                    st.formatting = !shown;
                    st.put(FORMATTING, &!shown);
                })
                .build(k)
                .key(format!("{p}-aa")),
        )
        .child(
            glyph(&EMOJI, "Emoji")
                .help(super::shortcut::emoji_help())
                .on_press(move |st: &mut State, tx: &mut Tx| {
                    if super::shortcut::system_palette() {
                        tx.focus(field_key(to), true);
                        crate::platform::character_palette();
                    } else {
                        super::post_actions::open_draft_emoji(st, to);
                    }
                })
                .build(k)
                .key(format!("{p}-emoji")),
        )
        .child(
            glyph(&AT, "Mention a role")
                .help("Mention a role")
                .disabled(sending)
                .on_press(move |st: &mut State, tx: &mut Tx| mention(st, to, tx))
                .build(k)
                .key(format!("{p}-at")),
        )
        // The picker and Send stay together at the right, on a line of their own when the box is
        // too narrow for every control. The glyphs' targets reach the padding, their glyphs
        // `INSET` in; Send's square is filled, so it is held off the padding by as much.
        .child(
            row()
                .grow(1.0)
                .justify_end()
                .items_center()
                .children(picker.map(|picker| el().pb(INSET - PAD).child(picker)))
                .child(
                    el().pr(INSET - PAD)
                        .pb(INSET - PAD)
                        .child(send.radius(RADIUS - INSET)),
                ),
        );
    out.child(field).child(controls)
}

/// A formatting control or its shortcut: Link opens the popover, the rest apply.
fn format(st: &mut State, to: Target, f: Format, tx: &mut Tx) {
    let Some(edit) = edit(st, to) else {
        return;
    };
    if f == Format::Link {
        let form = rich::link_form(edit);
        let first = if form.text.text.is_empty() {
            "link-text"
        } else {
            "link-url"
        };
        st.link = Some((to, form));
        tx.focus_when_shown(first, true);
        return;
    }
    f.apply(edit);
    changed(st, to);
    tx.focus(field_key(to), true);
}

/// The @ control: types `@`, which opens the role list where the box has one.
fn mention(st: &mut State, to: Target, tx: &mut Tx) {
    if let Target::Reply(id) = to {
        thread::mention::open(st, id);
        tx.focus(field_key(to), true);
        return;
    }
    let Some(edit) = edit(st, to) else {
        return;
    };
    edit.insert_user("@");
    changed(st, to);
    tx.focus(field_key(to), true);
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
    if v && super::shortcut::primary(ev) && m.shift && !m.alt {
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
        && thread::mention::key(st, id, ev)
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
fn phone_key(st: &mut State, to: Target, ev: &KeyEvent) -> bool {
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
fn link(st: &mut State) -> &mut LinkForm {
    &mut st
        .link
        .get_or_insert_with(|| (Target::NewThread, LinkForm::default()))
        .1
}

fn close(st: &mut State, tx: &mut Tx) {
    if let Some((to, _)) = st.link.take() {
        tx.focus(field_key(to), true);
    }
}

fn apply(st: &mut State, tx: &mut Tx) {
    let Some((to, form)) = st.link.clone() else {
        return;
    };
    if let Some(edit) = edit(st, to) {
        rich::apply_link(edit, &form);
        changed(st, to);
    }
    close(st, tx);
}

fn remove(st: &mut State, tx: &mut Tx) {
    let Some((to, form)) = st.link.clone() else {
        return;
    };
    if let Some(edit) = edit(st, to) {
        rich::remove_link(edit, &form);
        changed(st, to);
    }
    close(st, tx);
}

/// The link popover (D-938-1), at the selection: Text and Link, Return applies, Escape cancels,
/// and Remove while it edits a link. Its fields take focus from the box, so the caret's place is
/// kept while the box has it, and the popover opens there; the field is its anchor before any.
pub(crate) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Some((to, form)) = &st.link else {
        if let Some(at) = ["reply", "compose-text", "ticket-comment"]
            .into_iter()
            .find_map(|f| cx.caret(f))
        {
            st.link_at.set(Some(at));
        }
        return;
    };
    let text = TextInput::new(&form.text)
        .selection_color(crate::ui::theme::selection(k))
        .label("Text")
        .placeholder("Text")
        .width(None)
        .on_edit(|st: &mut State| &mut link(st).text)
        .on_submit(apply)
        .build(k)
        .key("link-text");
    let url = TextInput::new(&form.url)
        .selection_color(crate::ui::theme::selection(k))
        .label("Link")
        .placeholder("https://")
        .width(None)
        .on_edit(|st: &mut State| &mut link(st).url)
        .on_submit(apply)
        .build(k)
        .key("link-url");
    let mut buttons = row().w_full().gap(8.0).items_center();
    if form.editing {
        buttons = buttons.child(
            Button::new("Remove")
                .variant(ButtonVariant::Ghost)
                .on_press(remove)
                .build(k)
                .key("link-remove"),
        );
    }
    buttons = buttons
        .child(el().grow(1.0))
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close)
                .build(k)
                .key("link-cancel"),
        )
        .child(
            Button::new("Apply")
                .on_press(apply)
                .build(k)
                .key("link-apply"),
        );
    let popover = match st.link_at.get() {
        Some([x, y, ..]) => Popover::new("link-popover").at(x, y),
        None => Popover::new("link-popover").anchor_key(field_key(*to)),
    };
    popover
        .placement(Placement::TopStart)
        .label(if form.editing {
            "Edit link"
        } else {
            "Add link"
        })
        .width(320.0)
        .open(true)
        .on_close_tx(close)
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(text)
                .child(url)
                .child(buttons)
                .on_escape(close),
        )
        .build_overlay(k, layer);
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime};

    use super::super::thread::tests::opened;
    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::attach::Attached;
    use crate::ui::home;
    use crate::ui_tests::{KEPT, MAC, has, placeholder, press, texts};

    fn frame(rt: &mut Runtime<State>) {
        rt.frame(1.0 / 60.0);
    }

    fn chord(rt: &mut Runtime<State>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        frame(rt);
    }

    fn shift() -> Mods {
        Mods {
            shift: true,
            ..Mods::default()
        }
    }

    fn focused(rt: &Runtime<State>) -> Option<String> {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.focused && e.key.is_some())
            .and_then(|e| e.key)
    }

    /// Whether the focused element is the one keyed `key` or inside it.
    fn focus_in(rt: &Runtime<State>, key: &str) -> bool {
        let all = rt.elements();
        let mut at = all.iter().position(|e| e.focused);
        while let Some(i) = at {
            if all[i].key.as_deref() == Some(key) {
                return true;
            }
            at = all[i].parent;
        }
        false
    }

    /// The reply's draft, as the Markdown it would send.
    fn markdown(rt: &mut Runtime<State>) -> String {
        rich::to_markdown(thread::draft(&mut rt.state, 10))
    }

    fn type_reply(rt: &mut Runtime<State>, words: &str) {
        crate::ui_tests::tap(rt, "reply");
        frame(rt);
        for c in words.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    fn select_all(rt: &mut Runtime<State>) {
        rt.update(|st, _| {
            let e = thread::draft(st, 10);
            let end = e.text.len();
            e.set_selection(0, end);
        });
        frame(rt);
    }

    #[test]
    fn the_mac_reply_box_insets_send_as_far_as_plus() {
        let fake = Arc::new(Fake::console());
        let rt = opened(&fake, MAC, 10);
        insets_send_as_far_as_plus(&rt, "reply-rich", "send");
    }

    #[test]
    fn the_mac_new_thread_box_insets_send_as_far_as_plus() {
        let fake = Arc::new(Fake::console());
        let rt = crate::ui::channel::tests::opened(&fake, MAC, "channel-identities");
        insets_send_as_far_as_plus(&rt, "compose", "compose-send");
    }

    /// Send's gaps to the box's right and foot are +'s glyph's to its left and foot, and Send's
    /// corner is the box's less that inset.
    fn insets_send_as_far_as_plus(rt: &Runtime<State>, rich: &str, send: &str) {
        let all = rt.elements();
        let rect = |k: &str| {
            all.iter()
                .find(|e| e.key.as_deref() == Some(k))
                .unwrap_or_else(|| panic!("no {k}"))
                .rect
        };
        let send_key = send;
        let (bx, send) = (rect(rich), rect(send));
        let plus = all
            .iter()
            .filter(|e| e.key.as_deref() == Some("attach"))
            .map(|e| e.rect)
            .find(|r| r[0] >= bx[0] && r[0] < bx[0] + bx[2] && r[1] >= bx[1])
            .expect("no + in the box");
        let glyph = all
            .iter()
            .find(|i| {
                i.role == "icon"
                    && i.rect[0] >= plus[0]
                    && i.rect[1] >= plus[1]
                    && i.rect[0] + i.rect[2] <= plus[0] + plus[2]
                    && i.rect[1] + i.rect[3] <= plus[1] + plus[3]
            })
            .expect("+ draws no icon")
            .rect;
        let right = bx[0] + bx[2] - (send[0] + send[2]);
        let below = bx[1] + bx[3] - (send[1] + send[3]);
        let left = glyph[0] - bx[0];
        let under = bx[1] + bx[3] - (glyph[1] + glyph[3]);
        assert_eq!(
            (right, below),
            (left, under),
            "Send gaps, then plus gaps; box {bx:?} send {send:?} plus {plus:?} glyph {glyph:?}"
        );
        assert_eq!(left, INSET, "the controls row's inset");
        // The corners are concentric: Send's radius is the box's less the inset.
        let radius = |k: &str| {
            all.iter()
                .find(|e| e.key.as_deref() == Some(k))
                .unwrap()
                .radius
        };
        assert_eq!(radius(rich), 22.0, "the box's corner radius");
        assert_eq!(radius(send_key), 22.0 - INSET, "Send's corner radius");
    }

    #[test]
    fn the_mac_reply_box_holds_its_rows_as_named_glyphs() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        assert!(
            has(&rt, "reply-rich") && has(&rt, "reply-formatting") && has(&rt, "reply-controls")
        );
        icons::assert_glyph(&rt, "attach", "Attach");
        icons::assert_glyph(&rt, "send", "Send");
        // Each control is named, its tooltip names it and its shortcut, and it is a full target.
        let named = Format::ALL.map(|f| {
            (
                format!("reply-fmt-{}", f.slug()),
                f.name().to_owned(),
                format!("{} ({})", f.name(), f.keys()),
            )
        });
        let controls = [
            ("reply-aa", "Show formatting", "Show formatting"),
            (
                "reply-emoji",
                "Emoji",
                if cfg!(target_os = "macos") {
                    "Emoji (⌃⌘Space)"
                } else {
                    "Emoji"
                },
            ),
            ("reply-at", "Mention a role", "Mention a role"),
        ]
        .map(|(k, n, h)| (k.to_owned(), n.to_owned(), h.to_owned()));
        for (key, name, help) in named.into_iter().chain(controls) {
            let e = crate::ui_tests::on_screen(&rt)
                .into_iter()
                .find(|e| e.key.as_deref() == Some(&key))
                .unwrap_or_else(|| panic!("no {key}"));
            assert_eq!(e.accessible_name.as_deref(), Some(name.as_str()), "{key}");
            assert_eq!(e.help.as_deref(), Some(help.as_str()), "{key}");
            if cfg!(target_os = "linux") {
                assert!(
                    !e.help
                        .as_deref()
                        .unwrap_or_default()
                        .contains(['⌘', '⌥', '⌃']),
                    "{key}: Mac shortcut glyph in help"
                );
            }
            assert!(
                e.rect[2] >= icons::TARGET && e.rect[3] >= icons::TARGET,
                "{key} is {:?}",
                e.rect
            );
        }
        // Aa hides the formatting row and the choice is kept for the next start.
        crate::ui_tests::tap(&mut rt, "reply-aa");
        frame(&mut rt);
        assert!(!has(&rt, "reply-formatting") && !has(&rt, "reply-fmt-bold"));
        assert!(!kept(&rt.state.prefs));
        crate::ui_tests::tap(&mut rt, "reply-aa");
        frame(&mut rt);
        assert!(has(&rt, "reply-formatting"));
        assert!(kept(&rt.state.prefs));
        // The system palette is native to the Mac; elsewhere the same button opens our picker.
        rt.update(|st, _| {
            let draft = thread::draft(st, 10);
            *draft = rich::rich(TextEdit::new("ab"));
            draft.set_caret(1);
        });
        frame(&mut rt);
        let before = crate::platform::palettes();
        crate::ui_tests::tap(&mut rt, "reply-emoji");
        frame(&mut rt);
        if cfg!(target_os = "macos") {
            assert_eq!(crate::platform::palettes(), before + 1);
        } else {
            assert!(has(&rt, "emoji-search"));
            rt.update(|st, _| st.acts.search = TextEdit::new("cat"));
            frame(&mut rt);
            crate::ui_tests::tap(&mut rt, "emoji-cat");
            frame(&mut rt);
            assert_eq!(markdown(&mut rt), "a🐈b");
        }
        rt.update(|st, _| *thread::draft(st, 10) = rich::rich(TextEdit::default()));
        frame(&mut rt);
        crate::ui_tests::tap(&mut rt, "reply-at");
        frame(&mut rt);
        assert_eq!(markdown(&mut rt), "@");
    }

    /// D-1000-1: the new-line key ends a quote on its empty line, and Backspace right after a
    /// continued quote's mark removes the mark and keeps the text.
    #[test]
    fn new_line_and_backspace_end_a_quote_at_its_mark() {
        use rune::Block;
        for (keys, what) in [(1, "Backspace"), (2, "new-line on the empty quote line")] {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, MAC, 10);
            type_reply(&mut rt, "> a");
            chord(&mut rt, Key::Enter, shift());
            match keys {
                1 => press(&mut rt, Key::Backspace),
                _ => chord(&mut rt, Key::Enter, shift()),
            }
            let (text, block, lines) = {
                let mut out = None;
                rt.update(|st, _| {
                    let e = thread::draft(st, 10);
                    out = Some((
                        e.text.clone(),
                        e.active_block(),
                        e.line_of_byte(e.range().0),
                    ));
                });
                out.unwrap()
            };
            assert_eq!(
                (text.as_str(), block, lines),
                ("a\n", Block::Paragraph, 1),
                "{what}: the prefix goes, the text stays, the caret is on a plain line"
            );
        }
    }

    /// `1. ` right under a text line starts an item of its own, drawn with its mark: not a
    /// continuation of the text line, which Rune draws indented with no mark.
    #[test]
    fn a_numbered_mark_under_a_text_line_starts_its_own_item() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        type_reply(&mut rt, "a");
        chord(&mut rt, Key::Enter, shift());
        for c in "1. b".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        assert_eq!(markdown(&mut rt), "a\n1. b");
        let e = thread::draft(&mut rt.state, 10);
        assert_eq!(
            e.blocks(),
            &[rune::Block::Paragraph, rune::Block::Numbered(0)]
        );
        assert!(e.soft_breaks().is_empty(), "{:?}", e.soft_breaks());
    }

    #[test]
    fn return_sends_markdown_and_shift_return_adds_a_list_item() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        type_reply(&mut rt, "- one");
        chord(&mut rt, Key::Enter, shift());
        for c in "**two**".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        let draft = "- one\n- **two**";
        assert_eq!(markdown(&mut rt), draft);
        let saved = rt
            .state
            .prefs
            .get::<String>(&format!("draft:thread:{KEPT}:10"));
        assert_eq!(
            saved.as_deref(),
            Some(draft),
            "the draft is kept as Markdown"
        );
        press(&mut rt, Key::Enter);
        crate::ui_tests::until(&mut rt, |st| {
            st.prefs
                .get::<String>(&format!("draft:thread:{KEPT}:10"))
                .is_none()
        });
        let sent: Vec<serde_json::Value> = fake
            .written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with("/api/topics/10/reply"))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["text"], draft);
    }

    #[test]
    fn tab_goes_to_send_and_shift_tab_back_through_the_controls() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        type_reply(&mut rt, "hi");
        press(&mut rt, Key::Tab);
        assert_eq!(focused(&rt).as_deref(), Some("send"));
        assert_eq!(markdown(&mut rt), "hi", "Tab types nothing");
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        chord(&mut rt, Key::Tab, shift());
        assert_eq!(focused(&rt).as_deref(), Some("reply-fmt-code-block"));
    }

    #[test]
    fn the_link_popover_links_the_selection_edits_it_and_cancels() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let link = Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        };
        type_reply(&mut rt, "the docs");
        select_all(&mut rt);
        chord(&mut rt, Key::Text("u".into()), link);
        frame(&mut rt);
        assert!(has(&rt, "link-popover-content") && !has(&rt, "link-remove"));
        // At the caret (the end of the selection), not at the field's start.
        let at = rt.state.link_at.get().expect("the caret's place");
        let content = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("link-popover-content"))
            .expect("the popover");
        assert!(
            (content.rect[0] - at[0]).abs() < 40.0,
            "opened at the caret {at:?}, not the field: {:?}",
            content.rect
        );
        assert!(focus_in(&rt, "link-url"), "Text is the selection's");
        for c in "https://x.io".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        press(&mut rt, Key::Enter);
        assert!(
            !has(&rt, "link-popover-content"),
            "Return applies and closes"
        );
        assert_eq!(markdown(&mut rt), "[the docs](https://x.io)");
        // With the caret in the link the popover edits it, and Remove keeps the words.
        rt.update(|st, _| thread::draft(st, 10).set_caret(2));
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        chord(&mut rt, Key::Text("u".into()), link);
        frame(&mut rt);
        assert!(has(&rt, "link-remove"));
        press(&mut rt, Key::Escape);
        assert!(!has(&rt, "link-popover-content"), "Escape cancels");
        assert_eq!(markdown(&mut rt), "[the docs](https://x.io)");
        chord(&mut rt, Key::Text("u".into()), link);
        frame(&mut rt);
        crate::ui_tests::tap(&mut rt, "link-remove");
        frame(&mut rt);
        assert_eq!(markdown(&mut rt), "the docs");
    }

    #[test]
    fn a_url_pasted_over_a_selection_links_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        type_reply(&mut rt, "the docs");
        select_all(&mut rt);
        rt.paste_content(ClipboardContent::new("https://x.io"));
        frame(&mut rt);
        assert_eq!(markdown(&mut rt), "[the docs](https://x.io)");
    }

    fn roles_of(rt: &mut Runtime<State>) -> Vec<String> {
        let nav = home::nav(&mut rt.state).expect("the nav").clone();
        crate::ui::compose::Names::of(&nav).roles
    }

    fn sent_tags(fake: &Fake) -> Vec<serde_json::Value> {
        fake.written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with("/api/topics/10/reply"))
            .map(|(_, _, body)| {
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()["tags"].clone()
            })
            .collect()
    }

    /// What the field keyed `key` paints: the colours rendered over it (most common, and the one
    /// furthest from it), read from its pixels, not from its edit.
    pub(crate) fn painted(rt: &mut Runtime<State>, key: &str) -> String {
        let [x, y, w, h] = crate::ui_tests::rect(rt, key);
        let (pw, ph, rgba) = rt
            .capture_subtree_pixels("kit-root")
            .expect("the screen renders with no window")
            .to_rgba()
            .expect("the render has pixels");
        let screen = crate::ui_tests::rect(rt, "kit-root");
        crate::ui_tests::colours(pw, ph, &rgba, pw as f32 / screen[2], [x, y, w, h])
    }

    /// The ink the empty box `key` paints its placeholder in: the colour `drawn` looks for. It
    /// fails when the box paints no ink, so that no box passes by drawing nothing.
    pub(crate) fn placeholder_ink(rt: &mut Runtime<State>, key: &str) -> String {
        let seen = painted(rt, key);
        let (bg, ink) = seen.split_once(" ink=").expect(&seen);
        assert_ne!(
            bg.trim_start_matches("bg="),
            ink,
            "the empty box paints its placeholder"
        );
        ink.to_owned()
    }

    /// Whether the field keyed `key` paints its placeholder now: the furthest colour from its
    /// background is the placeholder's `ink`. Text, a pill or a mark paints in another (t-1001).
    pub(crate) fn drawn(rt: &mut Runtime<State>, key: &str, ink: &str) -> bool {
        let seen = painted(rt, key);
        let (bg, now) = seen.split_once(" ink=").expect(&seen);
        now == ink && bg.trim_start_matches("bg=") != ink
    }

    #[test]
    fn the_placeholder_shows_only_while_the_reply_box_holds_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let ink = placeholder_ink(&mut rt, "reply");
        let shown = |rt: &mut Runtime<State>| drawn(rt, "reply", &ink);
        assert!(shown(&mut rt), "empty box shows it");
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        rt.update(|st, _| Format::Bulleted.apply(thread::draft(st, 10)));
        frame(&mut rt);
        assert!(
            !shown(&mut rt),
            "a list mark with no text still draws the placeholder"
        );
        rt.update(|st, _| Format::Bulleted.apply(thread::draft(st, 10)));
        rt.update(|st, _| Format::Quote.apply(thread::draft(st, 10)));
        frame(&mut rt);
        assert!(
            !shown(&mut rt),
            "a quote mark with no text still draws the placeholder"
        );
        rt.update(|st, _| Format::Quote.apply(thread::draft(st, 10)));
        frame(&mut rt);
        assert!(shown(&mut rt), "back with the mark taken off");
    }

    #[test]
    fn the_reply_placeholder_goes_on_text_a_pill_or_a_file_and_comes_back_emptied_or_sent() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let ink = placeholder_ink(&mut rt, "reply");
        let shown = |rt: &mut Runtime<State>| drawn(rt, "reply", &ink);
        let empty = |rt: &mut Runtime<State>| {
            select_all(rt);
            press(rt, Key::Backspace);
            frame(rt);
        };
        type_reply(&mut rt, "x");
        assert!(!shown(&mut rt), "a typed character");
        press(&mut rt, Key::Backspace);
        frame(&mut rt);
        assert!(shown(&mut rt), "back once emptied");
        paste_in(&mut rt, ClipboardContent::new("pasted"));
        assert!(!shown(&mut rt), "a pasted text");
        empty(&mut rt);
        assert!(shown(&mut rt));
        press(&mut rt, Key::Text("@".into()));
        press(&mut rt, Key::Enter);
        assert_eq!(
            rich::tags(thread::draft(&mut rt.state, 10)).len(),
            1,
            "a pill"
        );
        assert!(!shown(&mut rt), "an inserted pill");
        empty(&mut rt);
        assert!(shown(&mut rt));
        rt.update(|st, _| {
            thread::files(st, 10)
                .unwrap()
                .1
                .push(Attached::held("a.txt"))
        });
        frame(&mut rt);
        assert!(!shown(&mut rt), "a file");
        rt.update(|st, _| thread::files(st, 10).unwrap().1.clear());
        frame(&mut rt);
        assert!(shown(&mut rt), "back once the file is removed");
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        rt.update(|st, _| Format::Bulleted.apply(thread::draft(st, 10)));
        press(&mut rt, Key::Text("x".into()));
        assert!(!shown(&mut rt));
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        press(&mut rt, Key::Enter);
        crate::ui_tests::until(&mut rt, |_| !sent_tags(&fake).is_empty());
        crate::ui_tests::until(&mut rt, sent);
        frame(&mut rt);
        assert!(shown(&mut rt), "back after a send");
    }

    /// Whether thread 10's reply went and emptied the box.
    pub(crate) fn sent(st: &State) -> bool {
        matches!(st.top(), crate::ui::Screen::Thread(t) if !t.sending && t.draft.text.is_empty())
    }

    #[test]
    fn the_new_thread_placeholder_shows_only_while_its_box_holds_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = crate::ui::channel::tests::opened(&fake, MAC, "channel-identities");
        let ink = placeholder_ink(&mut rt, "compose-text");
        let shown = |rt: &mut Runtime<State>| drawn(rt, "compose-text", &ink);
        assert!(shown(&mut rt), "empty box shows it");
        crate::ui_tests::tap(&mut rt, "compose-text");
        frame(&mut rt);
        rt.update(|st, _| Format::Numbered.apply(channel::draft(st).unwrap()));
        frame(&mut rt);
        assert!(!shown(&mut rt), "a list mark with no text");
        rt.update(|st, _| Format::Numbered.apply(channel::draft(st).unwrap()));
        frame(&mut rt);
        assert!(shown(&mut rt), "back with the mark taken off");
        press(&mut rt, Key::Text("x".into()));
        assert!(!shown(&mut rt), "a typed character");
        press(&mut rt, Key::Backspace);
        frame(&mut rt);
        assert!(shown(&mut rt), "back once emptied");
        rt.update(|st, _| channel::files(st).unwrap().1.push(Attached::held("a.txt")));
        frame(&mut rt);
        assert!(!shown(&mut rt), "a file");
        rt.update(|st, _| channel::files(st).unwrap().1.clear());
        frame(&mut rt);
        assert!(shown(&mut rt), "back once the file is removed");
        rt.update(|st, _| Format::Quote.apply(channel::draft(st).unwrap()));
        frame(&mut rt);
        assert!(!shown(&mut rt), "a quote mark with no text");
        rt.update(|st, _| Format::Quote.apply(channel::draft(st).unwrap()));
        frame(&mut rt);
        assert!(shown(&mut rt), "back with the quote taken off");
        paste_in(&mut rt, ClipboardContent::new("pasted"));
        assert!(!shown(&mut rt), "a pasted text");
        rt.update(|st, _| {
            let e = channel::draft(st).unwrap();
            let end = e.text.len();
            e.set_selection(0, end);
        });
        press(&mut rt, Key::Backspace);
        assert!(shown(&mut rt), "back once emptied");
        for c in "@sur".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        crate::ui_tests::tap(&mut rt, "choice-surveyor");
        frame(&mut rt);
        assert!(
            channel::draft(&mut rt.state)
                .unwrap()
                .text
                .starts_with("@surveyor"),
            "a pick"
        );
        assert!(!shown(&mut rt), "an inserted pick");
        rt.update(|st, _| {
            let e = channel::draft(st).unwrap();
            let end = e.text.len();
            e.set_selection(0, end);
        });
        press(&mut rt, Key::Backspace);
        press(&mut rt, Key::Text("x".into()));
        crate::ui_tests::tap(&mut rt, "compose-send");
        crate::ui_tests::until(
            &mut rt,
            |st| matches!(st.top(), crate::ui::Screen::Channel(c) if !c.sending && c.draft.blank()),
        );
        frame(&mut rt);
        assert!(shown(&mut rt), "back after a send");
    }

    /// Thread 500 as a Direct conversation with design: the box's words are "Message Design"
    /// on iPhone and "Reply" on the Mac.
    pub(crate) fn direct(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let body = serde_json::json!({
            "id": 500, "title": "T", "state": "open", "posts": [],
            "members": ["owner", "design"], "ticket": "t-9",
        });
        fake.serve("/api/topics/500", body.to_string());
        opened(fake, size, 500)
    }

    #[test]
    fn a_direct_reply_box_paints_its_placeholder_only_while_it_holds_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = direct(&fake, MAC);
        let ink = placeholder_ink(&mut rt, "reply");
        let shown = |rt: &mut Runtime<State>| drawn(rt, "reply", &ink);
        assert_eq!(placeholder(&rt, "reply").as_deref(), Some("Reply"));
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        rt.update(|st, _| Format::Quote.apply(thread::draft(st, 500)));
        frame(&mut rt);
        assert!(!shown(&mut rt), "a quote mark with no text");
        assert_eq!(placeholder(&rt, "reply").unwrap_or_default(), "");
        rt.update(|st, _| Format::Quote.apply(thread::draft(st, 500)));
        frame(&mut rt);
        assert!(shown(&mut rt), "back with the mark taken off");
        press(&mut rt, Key::Text("x".into()));
        assert!(!shown(&mut rt), "a typed character");
        press(&mut rt, Key::Backspace);
        frame(&mut rt);
        assert!(shown(&mut rt), "back once emptied");
        rt.update(|st, _| {
            thread::files(st, 500)
                .unwrap()
                .1
                .push(Attached::held("a.txt"))
        });
        frame(&mut rt);
        assert!(!shown(&mut rt), "a file");
        rt.update(|st, _| thread::files(st, 500).unwrap().1.clear());
        frame(&mut rt);
        assert!(shown(&mut rt), "back once the file is removed");
        paste_in(&mut rt, ClipboardContent::new("pasted"));
        assert!(!shown(&mut rt), "a pasted text");
        rt.update(|st, _| {
            let e = thread::draft(st, 500);
            let end = e.text.len();
            e.set_selection(0, end);
        });
        press(&mut rt, Key::Backspace);
        assert!(shown(&mut rt), "back once emptied");
        press(&mut rt, Key::Text("@".into()));
        press(&mut rt, Key::Enter);
        assert_eq!(
            rich::tags(thread::draft(&mut rt.state, 500)).len(),
            1,
            "a pill"
        );
        assert!(!shown(&mut rt), "an inserted pill");
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        press(&mut rt, Key::Enter);
        crate::ui_tests::until(&mut rt, sent);
        frame(&mut rt);
        assert!(shown(&mut rt), "back after a send");
    }

    #[test]
    fn typing_at_in_a_reply_opens_the_roles_and_a_pick_is_a_pill_the_reply_tags() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let roles = roles_of(&mut rt);
        assert!(roles.len() > 1, "{roles:?}");
        let role = roles[0].clone();
        let first: String = role.chars().take(1).collect();
        type_reply(&mut rt, "hi @");
        assert!(has(&rt, "reply-panel"), "typing @ opens the list");
        assert!(roles.iter().all(|r| has(&rt, &format!("reply-choice-{r}"))));
        press(&mut rt, Key::Text(first.clone()));
        for r in &roles {
            let shown = r.to_lowercase().starts_with(&first.to_lowercase());
            assert_eq!(has(&rt, &format!("reply-choice-{r}")), shown, "{r}");
        }
        press(&mut rt, Key::Enter);
        assert!(!has(&rt, "reply-panel"), "a pick closes the list");
        assert_eq!(
            markdown(&mut rt),
            format!("hi @{} ", roles_marked(&roles, &first))
        );
        let tags = rich::tags(thread::draft(&mut rt.state, 10));
        assert_eq!(tags.len(), 1, "one pill: {tags:?}");
        // Sent, the reply tags the role the pill names.
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        press(&mut rt, Key::Enter);
        crate::ui_tests::until(&mut rt, |_| !sent_tags(&fake).is_empty());
        assert_eq!(sent_tags(&fake), [serde_json::json!(tags)]);
    }

    #[test]
    fn at_typed_over_a_selection_opens_the_roles_and_a_pick_is_a_pill() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let roles = roles_of(&mut rt);
        type_reply(&mut rt, "say hello there");
        rt.update(|st, _| thread::draft(st, 10).set_selection(4, 9));
        frame(&mut rt);
        press(&mut rt, Key::Text("@".into()));
        assert_eq!(thread::draft(&mut rt.state, 10).text, "say @ there");
        assert!(has(&rt, "reply-panel"), "@ over a selection opens the list");
        press(&mut rt, Key::Enter);
        assert!(!has(&rt, "reply-panel"));
        let tags = rich::tags(thread::draft(&mut rt.state, 10));
        assert_eq!(tags.len(), 1, "one pill: {tags:?}");
        assert!(markdown(&mut rt).starts_with(&format!("say @{}", roles[0])));
    }

    /// The first role the list marks for what is typed after `@`.
    fn roles_marked(roles: &[String], typed: &str) -> String {
        roles
            .iter()
            .find(|r| r.to_lowercase().starts_with(&typed.to_lowercase()))
            .cloned()
            .unwrap()
    }

    #[test]
    fn the_reply_roles_take_tab_and_a_click_and_escape_closes_them() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let roles = roles_of(&mut rt);
        type_reply(&mut rt, "@");
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Tab);
        assert!(!has(&rt, "reply-panel"));
        assert!(
            focus_in(&rt, "reply"),
            "Tab picked, it did not move focus: {:?}",
            focused(&rt)
        );
        assert_eq!(markdown(&mut rt), format!("@{} ", roles[1]));
        assert_eq!(
            rich::tags(thread::draft(&mut rt.state, 10)),
            [roles[1].clone()]
        );
        // The @ control opens the list; a click on a row picks it; Escape closes the list.
        crate::ui_tests::tap(&mut rt, "reply-at");
        frame(&mut rt);
        assert!(has(&rt, "reply-panel"), "the @ control opens the list");
        press(&mut rt, Key::Escape);
        assert!(!has(&rt, "reply-panel"), "Escape closes it");
        crate::ui_tests::tap(&mut rt, "reply-at");
        frame(&mut rt);
        crate::ui_tests::tap(&mut rt, &format!("reply-choice-{}", roles[2]));
        frame(&mut rt);
        assert!(!has(&rt, "reply-panel"));
        assert_eq!(
            rich::tags(thread::draft(&mut rt.state, 10)),
            [roles[1].clone(), roles[2].clone()]
        );
        // A name no role has says so, and Return closes the list without picking.
        crate::ui_tests::tap(&mut rt, "reply-at");
        frame(&mut rt);
        press(&mut rt, Key::Text("z".into()));
        press(&mut rt, Key::Text("q".into()));
        assert!(has(&rt, "reply-panel") && !has(&rt, &format!("reply-choice-{}", roles[0])));
        press(&mut rt, Key::Enter);
        assert!(!has(&rt, "reply-panel"));
        assert_eq!(rich::tags(thread::draft(&mut rt.state, 10)).len(), 2);
    }

    fn paste_in(rt: &mut Runtime<State>, content: ClipboardContent) {
        rt.paste_content(content);
        frame(rt);
    }

    /// Command-Shift-V with `clip` on the clipboard: the box reads it and puts its text in.
    fn plain_paste(rt: &mut Runtime<State>, clip: &rune::clipboard::MemoryClipboard, text: &str) {
        clip.set_content(ClipboardContent::new(text));
        chord(rt, Key::Text("v".into()), cmd_shift());
        frame(rt);
    }

    fn cmd_shift() -> Mods {
        Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        }
    }

    /// A reply box on the Mac, with a clipboard of its own.
    fn with_clipboard() -> (Runtime<State>, rune::clipboard::MemoryClipboard) {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        (rt, clip)
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn control_shortcuts_format_the_reply_without_eating_editing_keys() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        type_reply(&mut rt, "words");
        let ctrl = |shift, alt| Mods {
            cmd: true,
            ctrl: true,
            shift,
            alt,
            ..Mods::default()
        };
        for (key, shift, alt, expected) in [
            ('b', false, false, "**words**"),
            ('i', false, false, "_words_"),
            ('x', true, false, "~~words~~"),
            ('7', true, false, "1. words"),
            ('8', true, false, "- words"),
            ('9', true, false, "> words"),
            ('e', false, false, "`words`"),
            ('c', true, true, "```\nwords\n```"),
        ] {
            rt.update(|st, _| *thread::draft(st, 10) = rich::from_markdown("words", &[]));
            frame(&mut rt);
            crate::ui_tests::tap(&mut rt, "reply");
            frame(&mut rt);
            select_all(&mut rt);
            assert!(focus_in(&rt, "reply"), "reply lost focus");
            assert!(thread::draft(&mut rt.state, 10).is_rich(), "draft is plain");
            chord(&mut rt, Key::Command(key), ctrl(shift, alt));
            frame(&mut rt);
            assert_eq!(markdown(&mut rt), expected, "Ctrl+{key}");
        }
        rt.update(|st, _| *thread::draft(st, 10) = rich::from_markdown("words", &[]));
        frame(&mut rt);
        crate::ui_tests::tap(&mut rt, "reply");
        frame(&mut rt);
        select_all(&mut rt);
        chord(&mut rt, Key::Command('u'), ctrl(true, false));
        assert!(has(&rt, "link-popover-content"));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn control_editing_keys_remain_with_the_text_field() {
        let (mut rt, _clip) = with_clipboard();
        type_reply(&mut rt, "hello");
        let mods = Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        };
        chord(&mut rt, Key::Command('a'), mods);
        chord(&mut rt, Key::Command('c'), mods);
        chord(&mut rt, Key::Right, Mods::default());
        chord(&mut rt, Key::Command('v'), mods);
        frame(&mut rt);
        assert_eq!(thread::draft(&mut rt.state, 10).text, "hellohello");
        chord(&mut rt, Key::Command('z'), mods);
        frame(&mut rt);
        assert_eq!(thread::draft(&mut rt.state, 10).text, "hello");
    }

    #[test]
    fn command_shift_v_pastes_the_text_as_it_stands() {
        let (mut rt, clip) = with_clipboard();
        type_reply(&mut rt, "a ");
        // The plain paste converts: Markdown copied as text becomes bold.
        paste_in(&mut rt, ClipboardContent::new("**bold**"));
        assert_eq!(markdown(&mut rt), "a **bold**");
        assert_eq!(thread::draft(&mut rt.state, 10).text, "a bold");
        // Command-Shift-V reads the clipboard, and what it holds goes in as typed.
        rt.update(|st, _| thread::draft(st, 10).set_selection(0, 6));
        plain_paste(&mut rt, &clip, "**bold** https://x.io");
        assert_eq!(
            thread::draft(&mut rt.state, 10).text,
            "**bold** https://x.io"
        );
        assert_eq!(markdown(&mut rt), "\\*\\*bold\\*\\* https://x.io");
        assert!(rich::tags(thread::draft(&mut rt.state, 10)).is_empty());
        // Ctrl-Shift-V is delivered as a command key on Linux.
        #[cfg(not(target_os = "macos"))]
        {
            select_all(&mut rt);
            clip.set_content(ClipboardContent::new("literal"));
            chord(
                &mut rt,
                Key::Command('v'),
                Mods {
                    cmd: true,
                    ctrl: true,
                    shift: true,
                    ..Mods::default()
                },
            );
            frame(&mut rt);
            assert_eq!(thread::draft(&mut rt.state, 10).text, "literal");
        }
        // A URL pasted plain over a selection is not turned into a link either.
        select_all(&mut rt);
        plain_paste(&mut rt, &clip, "https://x.io");
        assert_eq!(markdown(&mut rt), "https://x.io");
        select_all(&mut rt);
        paste_in(&mut rt, ClipboardContent::new("https://y.io"));
        assert_eq!(markdown(&mut rt), "[https://x.io](https://y.io)");
    }

    /// One character put in by Command-Shift-V is text, not typing: a `*` that would close
    /// `**bold**` typed stays an asterisk.
    #[test]
    fn one_character_pasted_is_never_read_as_typed_markdown() {
        let (mut rt, clip) = with_clipboard();
        type_reply(&mut rt, "**bold*");
        assert_eq!(thread::draft(&mut rt.state, 10).text, "**bold*");
        plain_paste(&mut rt, &clip, "*");
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "**bold**");
        assert!(edit.marks().is_empty(), "the asterisks are text, not bold");
        assert_eq!(markdown(&mut rt), "\\*\\*bold\\*\\*");
    }

    /// A role's name that was pasted, by either paste, is text when a space follows it: no pill,
    /// no tag. Typed from `@`, the same name is a pill (the test above).
    #[test]
    fn a_role_name_pasted_then_a_space_is_text_and_tags_nobody() {
        let (mut rt, clip) = with_clipboard();
        type_reply(&mut rt, "hi ");
        paste_in(&mut rt, ClipboardContent::new("@surveyor"));
        type_reply(&mut rt, " ");
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "hi @surveyor ");
        assert!(rich::tags(edit).is_empty());
        assert!(rich::pills(edit).is_empty());
        plain_paste(&mut rt, &clip, "@flywheel");
        type_reply(&mut rt, " ");
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "hi @surveyor @flywheel ");
        assert!(rich::tags(edit).is_empty());
        assert!(rich::pills(edit).is_empty());
    }

    /// A paste into the name of an open list, even one character, makes a name that was not all
    /// typed: the rest typed after it and a space leave text, not a pill.
    #[test]
    fn a_name_part_pasted_into_an_open_list_is_text_when_a_space_follows() {
        let (mut rt, clip) = with_clipboard();
        type_reply(&mut rt, "@");
        plain_paste(&mut rt, &clip, "s");
        for c in "urveyor ".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "@surveyor ");
        assert!(rich::tags(edit).is_empty());
        assert!(rich::pills(edit).is_empty());
        select_all(&mut rt);
        press(&mut rt, Key::Backspace);
        press(&mut rt, Key::Text("@".into()));
        paste_in(&mut rt, ClipboardContent::new("s"));
        for c in "urveyor ".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "@surveyor ");
        assert!(rich::tags(edit).is_empty());
        assert!(rich::pills(edit).is_empty());
    }

    /// A single `@` pasted, by either paste, is not a typed one: it opens no list, so a name
    /// typed after it and a space is text.
    #[test]
    fn a_pasted_at_sign_opens_no_list_and_the_name_after_it_is_text() {
        let (mut rt, clip) = with_clipboard();
        type_reply(&mut rt, "hi ");
        paste_in(&mut rt, ClipboardContent::new("@"));
        assert!(!has(&rt, "reply-panel"));
        for c in "surveyor ".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "hi @surveyor ");
        assert!(rich::tags(edit).is_empty() && rich::pills(edit).is_empty());
        plain_paste(&mut rt, &clip, "@");
        assert!(!has(&rt, "reply-panel"));
        for c in "flywheel ".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "hi @surveyor @flywheel ");
        assert!(rich::tags(edit).is_empty() && rich::pills(edit).is_empty());
    }

    /// A pick replaces the whole name the caret is in, not only what stands before the caret.
    #[test]
    fn a_pick_in_the_middle_of_a_name_replaces_all_of_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        type_reply(&mut rt, "@surveyor");
        assert!(has(&rt, "reply-panel"));
        rt.update(|st, _| thread::draft(st, 10).set_caret(4));
        frame(&mut rt);
        press(&mut rt, Key::Enter);
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "@surveyor ");
        assert_eq!(rich::tags(edit), ["surveyor".to_owned()]);
    }

    /// The thread reads `@role` only where no letter, digit, `_` or `.` comes before it, so
    /// the box makes no pill there, typed or by the @ control, which puts a space first.
    #[test]
    fn a_name_joined_to_a_word_before_its_at_sign_is_not_a_pill() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        type_reply(&mut rt, "x.@");
        assert!(!has(&rt, "reply-panel"));
        for c in "surveyor ".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "x.@surveyor ");
        assert!(rich::tags(edit).is_empty() && rich::pills(edit).is_empty());
        select_all(&mut rt);
        press(&mut rt, Key::Backspace);
        for c in "x.".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        crate::ui_tests::tap(&mut rt, "reply-at");
        frame(&mut rt);
        assert!(has(&rt, "reply-panel"));
        for c in "surveyor ".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "x. @surveyor ");
        assert_eq!(rich::tags(edit), ["surveyor".to_owned()]);
        // Where the thread reads it, the name is the pill: after a space.
        assert_eq!(markdown(&mut rt), "x. @surveyor ");
    }

    /// An image on the clipboard and no text: Command-Shift-V puts in no text and attaches
    /// nothing, and a clipboard with nothing in it leaves nothing armed for the next paste.
    #[test]
    fn command_shift_v_with_no_text_puts_in_nothing_and_arms_nothing() {
        let (mut rt, clip) = with_clipboard();
        type_reply(&mut rt, "a ");
        let png = crate::pictures::tests::picture(4, 4, false, ::image::ImageFormat::Png);
        let image = rune::ClipboardImage::from_png(png).unwrap();
        clip.set_content(ClipboardContent::new("").with_image(image));
        chord(&mut rt, Key::Text("v".into()), cmd_shift());
        frame(&mut rt);
        assert!(!has(&rt, "chip-0"), "the image is not attached");
        assert_eq!(thread::draft(&mut rt.state, 10).text, "a ");
        clip.set_content(ClipboardContent::new(""));
        chord(&mut rt, Key::Text("v".into()), cmd_shift());
        frame(&mut rt);
        // The next paste, from the context menu, is read as Markdown.
        paste_in(&mut rt, ClipboardContent::new("**bold**"));
        assert_eq!(markdown(&mut rt), "a **bold**");
    }

    /// Two presses before the first read answers: each one puts in its own text, as typed.
    #[test]
    fn two_command_shift_v_presses_in_a_row_both_paste_plain() {
        let (mut rt, clip) = with_clipboard();
        type_reply(&mut rt, "a ");
        clip.set_content(ClipboardContent::new("**x**"));
        for _ in 0..2 {
            rt.key(KeyEvent {
                key: Key::Text("v".into()),
                mods: cmd_shift(),
            });
        }
        rt.frame(0.6);
        frame(&mut rt);
        assert_eq!(thread::draft(&mut rt.state, 10).text, "a **x****x**");
        assert!(rich::tags(thread::draft(&mut rt.state, 10)).is_empty());
        assert_eq!(markdown(&mut rt), "a \\*\\*x\\*\\*\\*\\*x\\*\\*");
    }

    #[test]
    fn markdown_pasted_into_an_untouched_new_thread_box_is_formatting() {
        let fake = Arc::new(Fake::console());
        let mut rt = crate::ui::channel::tests::opened(&fake, MAC, "channel-identities");
        // The box as a fresh draft leaves it: a plain edit. The field makes it rich as it draws,
        // before any paste reaches it (`channel::edit`), so Markdown pasted first is formatting.
        rt.update(|st, _| *channel::draft(st).unwrap() = TextEdit::new(""));
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.paste_content(ClipboardContent::new("**bold**"));
        frame(&mut rt);
        let edit = channel::draft(&mut rt.state).unwrap();
        assert_eq!(
            edit.text, "bold",
            "the asterisks are the formatting, not text"
        );
        assert_eq!(rich::to_markdown(edit), "**bold**");
    }

    #[test]
    fn a_pasted_role_name_stays_text_and_tags_nobody() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let role = roles_of(&mut rt)[0].clone();
        type_reply(&mut rt, "ask ");
        paste_in(&mut rt, ClipboardContent::new(format!("@{role} please")));
        assert_eq!(
            thread::draft(&mut rt.state, 10).text,
            format!("ask @{role} please")
        );
        assert!(rich::tags(thread::draft(&mut rt.state, 10)).is_empty());
    }

    /// Closes thread 10 and opens it again, as leaving the thread and coming back does, with
    /// Home's nav unread when `nav_gone`.
    fn reopen(rt: &mut Runtime<State>, nav_gone: bool) {
        rt.update(|st, _| crate::ui::back(st));
        frame(rt);
        rt.update(|st, _| {
            if nav_gone {
                for (_, s) in st.screens.iter_mut() {
                    if let crate::ui::Screen::Home(h) = s {
                        h.read = home::Read::Loading;
                    }
                }
            }
            thread::open(st, KEPT.into(), 10, "Again".into());
        });
        frame(rt);
        assert_eq!(home::nav(&mut rt.state).is_none(), nav_gone);
    }

    #[test]
    fn a_pasted_role_name_is_text_again_when_the_thread_is_reopened() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let role = roles_of(&mut rt)[0].clone();
        type_reply(&mut rt, "ask ");
        paste_in(&mut rt, ClipboardContent::new(format!("@{role} please")));
        reopen(&mut rt, false);
        assert_eq!(markdown(&mut rt), format!("ask @{role} please"));
        assert!(rich::tags(thread::draft(&mut rt.state, 10)).is_empty());
    }

    #[test]
    fn a_picked_role_is_a_pill_again_when_the_thread_is_reopened_with_no_nav() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        let role = roles_of(&mut rt)[0].clone();
        type_reply(&mut rt, "hi @");
        press(&mut rt, Key::Enter);
        let picked = rich::tags(thread::draft(&mut rt.state, 10));
        assert_eq!(picked.len(), 1, "{picked:?}");
        type_reply(&mut rt, &format!("and @{role}"));
        reopen(&mut rt, true);
        assert_eq!(rich::tags(thread::draft(&mut rt.state, 10)), picked);
        assert_eq!(markdown(&mut rt), format!("hi @{} and @{role}", picked[0]));
    }

    #[test]
    fn pasted_rich_text_keeps_bold_italic_strike_links_lists_quotes_and_code_only() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        type_reply(&mut rt, "x");
        select_all(&mut rt);
        let html = concat!(
            "<p><b>bold</b> <i>it</i> <s>gone</s> <u>under</u> ",
            "<span style=\"color:red;font-family:Comic Sans MS;font-size:30px\">plain</span> ",
            "<a href=\"https://x.io\">site</a> <code>c</code></p>",
            "<ul><li>one</li><li>two</li></ul><blockquote>quoted</blockquote>",
        );
        paste_in(&mut rt, ClipboardContent::new("fallback").with_html(html));
        let md = markdown(&mut rt);
        for want in [
            "**bold**",
            "_it_",
            "~~gone~~",
            "[site](https://x.io)",
            "`c`",
            "- one",
            "- two",
            "> quoted",
        ] {
            assert!(md.contains(want), "{want} in {md:?}");
        }
        assert!(md.contains("under") && md.contains("plain"), "{md:?}");
        assert!(
            !md.contains("<u>") && !md.contains("color") && !md.contains("Comic"),
            "{md:?}"
        );
        let edit = thread::draft(&mut rt.state, 10);
        let kinds: Vec<_> = edit
            .marks()
            .iter()
            .map(|m| format!("{:?}", m.mark))
            .collect();
        assert!(
            kinds.iter().all(
                |k| ["Bold", "Italic", "Strike", "Code"].contains(&k.as_str())
                    || k.starts_with("Link")
            ),
            "only the kept marks: {kinds:?}"
        );
    }

    #[test]
    fn rich_text_pasted_into_a_code_block_is_plain_text() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        type_reply(&mut rt, "```");
        paste_in(
            &mut rt,
            ClipboardContent::new("let a = 1;").with_html("<p><b>let</b> <i>a</i> = 1;</p>"),
        );
        let edit = thread::draft(&mut rt.state, 10);
        assert_eq!(edit.text, "let a = 1;");
        assert!(edit.marks().is_empty(), "{:?}", edit.marks());
        assert_eq!(edit.blocks(), &[rune::Block::Code]);
    }

    /// What one element draws: the size of its box in pixels and the pixels in it, cut to what is
    /// drawn (a capture of one element is transparent where nothing is).
    type Ink = (u32, u32, Vec<[u8; 4]>);

    fn ink((w, h, rgba): &(u32, u32, Vec<u8>)) -> Ink {
        let at = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        let (mut x0, mut y0, mut x1, mut y1) = (*w, *h, 0, 0);
        for (x, y) in (0..*h).flat_map(|y| (0..*w).map(move |x| (x, y))) {
            if at(x, y)[3] > 0x08 {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
        if x1 <= x0 {
            return (0, 0, Vec::new());
        }
        let cut = (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| at(x, y)))
            .collect();
        (x1 - x0, y1 - y0, cut)
    }

    /// The width, height and weight (the sum of the opacity) of what is drawn.
    fn size(i: &Ink) -> [f32; 3] {
        [
            i.0 as f32,
            i.1 as f32,
            i.2.iter().map(|p| f32::from(p[3]) / 255.0).sum(),
        ]
    }

    /// How much more `i` draws than `plain`, in width, height and weight. A ratio is the same in
    /// the box and in the thread whichever type size each draws at.
    fn against(i: &Ink, plain: &Ink) -> [f32; 3] {
        let (a, b) = (size(i), size(plain));
        [a[0] / b[0], a[1] / b[1], a[2] / b[2]]
    }

    /// How alike two drawings are in shape: `a` stretched to the size of `b`, then the share of
    /// pixels drawn in either that are drawn in both.
    fn alike(a: &Ink, b: &Ink) -> f32 {
        let drawn = |i: &Ink, x: u32, y: u32| i.2[(y * i.0 + x) as usize][3] > 0x30;
        let (mut both, mut either) = (0_u32, 0_u32);
        for (x, y) in (0..b.1).flat_map(|y| (0..b.0).map(move |x| (x, y))) {
            let (da, db) = (drawn(a, x * a.0 / b.0, y * a.1 / b.1), drawn(b, x, y));
            both += u32::from(da && db);
            either += u32::from(da || db);
        }
        both as f32 / either.max(1) as f32
    }

    /// The reply box holding what `md` reads as, and the post that the box would send, drawn in
    /// one window: the window, the box's own drawing of its text and the thread's drawing of the
    /// post's body.
    fn box_and_post(md: &str) -> (Runtime<State>, Ink, Ink) {
        let roles = vec!["surveyor".to_owned()];
        let edit = rich::from_markdown(md, &roles);
        let sent = rich::to_markdown(&edit);
        assert_eq!(sent, md, "the box writes back what was typed");
        let fake = Arc::new(Fake::console());
        let body = serde_json::json!({"id": 500, "title": "T", "state": "open",
            "members": ["design", "surveyor"],
            "posts": [{"id": 1, "at": 1_796_209_800_000_i64, "sender": "design",
                "kind": "reply", "text": sent}]});
        fake.serve("/api/topics/500", body.to_string());
        let mut rt = opened(&fake, MAC, 500);
        rt.update(|st, _| *thread::draft(st, 500) = edit);
        frame(&mut rt);
        let mut shot = |key: &str| {
            let px = rt
                .capture_subtree_pixels(key)
                .expect("the element renders with no window");
            ink(&px.to_rgba().expect("the render has pixels"))
        };
        let (drawn_box, drawn_post) = (shot("reply"), shot("body-1"));
        (rt, drawn_box, drawn_post)
    }

    /// app.md, What the box shows is what the thread draws: for each row of the formatting row
    /// and a pill, the box's own drawing of its text and the thread's drawing of the Markdown the
    /// box sends show the same mark. A mark is measured against the same words with no
    /// formatting, in the box and in the thread, since the two draw at their own type sizes.
    #[test]
    fn what_the_box_sends_is_drawn_in_the_thread_as_the_box_shows_it() {
        /// What a row's two drawings must show, as ratios against the unformatted words.
        enum Show {
            /// At least this wide, tall and heavy in both, and the same in both to a tenth.
            Same([f32; 3]),
            /// At least this wide, tall and heavy in both: the box and the thread paint the mark
            /// with their own chip, panel or marker.
            Atleast([f32; 3]),
            /// The shape of the words, which no ratio tells from upright text: the box's drawing
            /// is nearer to the thread's drawing than to the thread's drawing of plain words.
            Shape,
        }
        use Show::{Atleast, Same, Shape};
        // (what the box holds, the same words with the formatting off, what both must show)
        let rows = [
            ("a **b** c", "a b c", Same([1.0, 1.0, 1.05])),
            ("a _b_ c", "a b c", Shape),
            ("a ~~b~~ c", "a b c", Same([1.0, 1.0, 1.03])),
            ("a `b` c", "a b c", Atleast([1.0, 1.3, 1.0])),
            ("a [n](https://x.io) c", "a n c", Same([1.0, 1.15, 1.04])),
            ("- a\n- b", "a\n\nb", Atleast([2.5, 0.5, 1.3])),
            ("1. a\n2. b", "a\n\nb", Atleast([3.0, 0.5, 1.5])),
            ("> a", "a", Atleast([2.5, 1.2, 1.1])),
            ("```\na\n```", "a", Atleast([30.0, 2.0, 30.0])),
            ("@surveyor hi", "surveyor hi", Same([1.3, 1.3, 2.0])),
        ];
        for (md, plain, show) in rows {
            let (_, boxed, posted) = box_and_post(md);
            let (_, plain_box, plain_post) = box_and_post(plain);
            let (b, p) = (against(&boxed, &plain_box), against(&posted, &plain_post));
            let what = format!("{md:?}: the box draws {b:?}, the thread {p:?}");
            match show {
                Same(least) | Atleast(least) => {
                    assert!(
                        (0..3).all(|k| b[k] >= least[k] && p[k] >= least[k]),
                        "{what}"
                    );
                    if matches!(show, Same(_)) {
                        assert!((0..3).all(|k| (b[k] - p[k]).abs() <= 0.1 * b[k]), "{what}");
                    }
                }
                Shape => assert!(
                    alike(&boxed, &posted) > alike(&boxed, &plain_post) + 0.05,
                    "{md:?}: the thread draws it as the box does, not as plain words"
                ),
            }
        }
    }

    /// Plain `---` in the box is three hyphens in the thread, not a rule or a heading.
    #[test]
    fn plain_markdown_typed_in_the_box_is_the_same_text_in_the_thread() {
        for typed in [
            "---",
            "text\n---",
            "text\n===",
            "-",
            "&copy; and &amp;",
            "    four spaces",
            "<https://example.com>",
        ] {
            let sent = rich::to_markdown(&rich::rich(TextEdit::new(typed)));
            let (mut rt, _, _) = box_and_post(&sent);
            // The box held the same words: empty it, so the texts left are the post's.
            rt.update(|st, _| *thread::draft(st, 500) = TextEdit::new(""));
            frame(&mut rt);
            // The thread sets a name it links apart with bidi marks; they are not text.
            let shown: Vec<String> = texts(&rt)
                .iter()
                .map(|t| t.replace(['\u{2066}', '\u{2069}'], ""))
                .collect();
            let last = typed.rsplit('\n').next().unwrap();
            assert!(
                shown.iter().any(|t| t.contains(last)),
                "{typed:?} sent as {sent:?}: the thread draws {shown:?}"
            );
        }
    }

    /// D-938-3: the thread draws `@role` for a role the nav names as the pill the box shows,
    /// and the pill stays a link to that role; `@word` naming no role stays plain text.
    #[test]
    fn a_pill_sent_is_drawn_in_the_thread_as_a_pill_that_links_to_the_role() {
        let (mut rt, pill_box, pill_post) = box_and_post("@surveyor hi");
        let (_, _, linked) = box_and_post("[@surveyor](https://x.io) hi");
        assert!(
            alike(&pill_box, &pill_post) > 0.9,
            "the thread draws the pill as the box does: {}",
            alike(&pill_box, &pill_post)
        );
        assert!(
            alike(&pill_box, &pill_post) > alike(&pill_box, &linked) + 0.3,
            "not as a link set in the text"
        );
        let press = |rt: &mut Runtime<State>, words: &str| {
            rt.accessibility_action_by_role("link", words, rune::rune_a11y::Action::Click, None)
        };
        assert_eq!(press(&mut rt, "@surveyor"), Ok(true), "the pill is a link");
        frame(&mut rt);
        assert!(
            rt.state.screens.iter().any(|(_, s)| {
                matches!(s, crate::ui::Screen::Channel(c) if c.place == channel::Place::Role("surveyor".into()))
            }),
            "the pill opens the role"
        );
        let (mut rt, _, _) = box_and_post("@nobody hi");
        assert!(
            press(&mut rt, "@nobody").is_err(),
            "a name that is no role is plain text"
        );
    }
}
