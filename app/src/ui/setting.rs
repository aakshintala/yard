//! One operating setting (D-326-1): one field holding its value as `yard set` takes it, a
//! required "why", Set, and "Use the default" when it is set. A number takes the number
//! keyboard on the iPhone and has its bound beside it, as the read gives it. The console's
//! refusal shows under the field in its own words.

use rune::{El, InputMode, TextEdit, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};

use super::settings::{self, note};
use super::{Device, Screen, State};
use crate::client::picture::WriteError;
use crate::client::settings::{self as client, Operating, Settings as Read};

pub struct Setting {
    pub op: Operating,
    pub value: TextEdit,
    pub why: TextEdit,
    pub busy: bool,
    /// The console's refusal, in its words.
    pub refused: Option<String>,
    /// What the last write came to, when it was done.
    pub line: Option<String>,
    /// The value a write that was done sent: the next read of the setting replaces the editor's
    /// value with the one now in force, unless the owner has typed another since.
    reload: Option<String>,
    /// The value typed when the write in flight was sent.
    sent: String,
}

impl Setting {
    pub fn new(op: &Operating) -> Setting {
        Setting {
            value: TextEdit::new(client::typed(&op.value)),
            why: TextEdit::default(),
            busy: false,
            refused: None,
            line: None,
            reload: None,
            sent: String::new(),
            op: op.clone(),
        }
    }

    /// What Settings read again: the setting's row as it is now. Who holds it and its default
    /// follow it at once; the typed value is replaced only after a write of this screen, never
    /// under the owner's hand.
    pub(super) fn refresh(&mut self, read: Option<&Read>) {
        let Some(op) = read.and_then(|r| r.operating.iter().find(|o| o.key == self.op.key)) else {
            return;
        };
        self.op = op.clone();
        if let Some(sent) = self.reload.take()
            && self.value.text.trim() == sent
        {
            self.value = TextEdit::new(client::typed(&op.value));
        }
    }
}

fn find(st: &mut State) -> Option<&mut Setting> {
    match st.top_mut() {
        Screen::Setting(s) => Some(s),
        _ => None,
    }
}

/// Sends the value typed, or with `clear` the file's value, with the why typed.
fn write(st: &mut State, clear: bool) {
    let Some(s) = find(st) else {
        return;
    };
    if s.busy {
        return;
    }
    let why = s.why.text.trim().to_owned();
    if why.is_empty() {
        s.refused = Some("Say why you are changing it".into());
        return;
    }
    s.busy = true;
    s.refused = None;
    s.line = Some("Sending".into());
    s.sent = s.value.text.trim().to_owned();
    let key = s.op.key.clone();
    let value = s.value.text.trim().to_owned();
    settings::send(
        st,
        move |f, o| match clear {
            true => client::clear(f, o, &key, &why),
            false => client::set(f, o, &key, &value, &why),
        },
        landed,
    );
}

fn landed(screen: &mut Screen, answer: Result<String, WriteError>) {
    let Screen::Setting(s) = screen else {
        return;
    };
    s.busy = false;
    match answer {
        Err(WriteError::Refused(words)) => {
            s.refused = Some(words);
            s.line = None;
        }
        answer => {
            if answer.is_ok() {
                s.reload = Some(std::mem::take(&mut s.sent));
                s.why = TextEdit::default();
            }
            s.line = Some(settings::said(answer, "Done"));
        }
    }
}

pub fn view(s: &Setting, k: &Kit, back: bool, _device: &Device) -> El {
    let number = s.op.value.is_number();
    let mut value = TextInput::new(&s.value)
        .label("Value")
        .width(None)
        .invalid(s.refused.is_some())
        .read_only(s.busy)
        .on_edit(|st: &mut State| match st.top_mut() {
            Screen::Setting(s) => &mut s.value,
            _ => unreachable!("the field is drawn only on its screen"),
        });
    if number {
        value = value.input_mode(InputMode::Numeric);
    }
    let mut field = row().w_full().gap(8.0).center_y().child(value.build(k).key("setting-value").grow(1.0));
    if let Some(bound) = s.op.bound.as_ref().filter(|_| number) {
        field = field.child(text(bound.clone()).font(k.ty.small).color(k.c.text_muted).key("setting-bound"));
    }
    let mut body = col().w_full().px(16.0).pt(8.0).gap(8.0).child(field);
    if let Some(r) = &s.refused {
        body = body.child(text(r.clone()).font(k.ty.ui).color(k.c.danger.fg).wrap().key("setting-refused"));
    }
    let why = TextInput::new(&s.why)
        .label("Why")
        .placeholder("Why are you changing it?")
        .width(None)
        .read_only(s.busy)
        .on_edit(|st: &mut State| match st.top_mut() {
            Screen::Setting(s) => &mut s.why,
            _ => unreachable!("the field is drawn only on its screen"),
        })
        .build(k)
        .key("setting-why");
    let mut buttons = row().w_full().flex_wrap().gap(8.0).child(
        Button::new("Set")
            .variant(ButtonVariant::Contrast)
            .disabled(s.busy)
            .on_press(|st: &mut State| write(st, false))
            .build(k)
            .key("setting-set"),
    );
    if s.op.is_set() {
        buttons = buttons.child(
            Button::new("Use the default")
                .disabled(s.busy)
                .on_press(|st: &mut State| write(st, true))
                .build(k)
                .key("setting-clear"),
        );
    }
    body = body
        .child(why)
        .child(buttons)
        .child(
            text(format!("Default {}", client::typed(&s.op.default)))
                .font(k.ty.small)
                .color(k.c.text_muted),
        );
    let mut out = col()
        .key("setting")
        .w_full()
        .h_full()
        .child(settings::head(&s.op.key, back, k))
        .child(body);
    if let Some(l) = &s.line {
        out = out.child(note(l.clone(), k).key("setting-line"));
    }
    out
}
