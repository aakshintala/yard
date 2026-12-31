//! The box on the Mac (app.md, "The box on the Mac"): one rounded box holding the formatting
//! row, the text and the controls row (+, Aa, emoji, @ and Send), with its keys, its paste rules
//! and the link popover (D-938-1). The text is `rich`'s; iPhone keeps its own box (`phone_box`).

mod keys;
#[cfg(test)]
pub(crate) mod tests;

use keys::*;
pub(super) use keys::{keep_pills, restore};
pub(crate) use keys::{key, paste};

use rune::prefs::Prefs;
use rune::{Cx, El, Icon, Key, KeyEvent, TextEdit, Tx, col, el, icon, row};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit, Placement, TextArea};
use rune_kit::{Popover, TextInput};

use super::attach::{self, Target};
use super::rich::{self, Format, LinkForm, Tab};
use super::{Device, State, channel, icons, lines, thread};

/// The prefs key that keeps whether the formatting row is shown.
const FORMATTING: &str = "box:formatting";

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
                .help("Emoji (⌃⌘Space)")
                .on_press(move |_: &mut State, tx: &mut Tx| {
                    tx.focus(field_key(to), true);
                    crate::platform::character_palette();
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
