//! The address field: the console's address, typed at first launch and from "Change address".

use rune::{El, TextEdit, Tx, col, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};

use super::{Device, ORIGIN, Screen, State, home};
use crate::address;
use crate::client::{ReadError, nav};

pub(crate) struct Field {
    pub(crate) edit: TextEdit,
    /// The one line under the field.
    pub(crate) error: Option<String>,
    /// A typed origin is being checked.
    pub(crate) checking: bool,
}

impl Field {
    pub(crate) fn new(typed: impl Into<String>) -> Field {
        Field {
            edit: TextEdit::new(typed.into()),
            error: None,
            checking: false,
        }
    }
}

/// The field's submit: checks the typed address and reads the nav from it.
pub(crate) fn submit(st: &mut State, _: &mut Tx) {
    let Screen::Field(field) = st.top_mut() else {
        return;
    };
    if field.checking {
        return;
    }
    match address::origin(&field.edit.text) {
        Err(line) => field.error = Some(line.to_owned()),
        Ok(origin) => {
            field.checking = true;
            field.error = None;
            super::read(st, origin, nav::get, checked);
        }
    }
}

fn checked(st: &mut State, origin: String, answer: Result<nav::Nav, ReadError>) {
    let Screen::Field(field) = st.top_mut() else {
        return;
    };
    field.checking = false;
    match answer {
        Ok(nav) => {
            let before: Option<String> = crate::prefs::get(&st.prefs, ORIGIN);
            if let Err(e) = crate::prefs::set(&mut st.prefs, ORIGIN, &origin) {
                // Prefs holds a value that failed to save for this run: put the old one back, so
                // the kept origin is the one that will still be there at the next launch.
                eprintln!("yard: {e}");
                let _ = match before {
                    Some(old) => crate::prefs::set(&mut st.prefs, ORIGIN, &old),
                    None => st.prefs.remove(ORIGIN),
                };
                if let Screen::Field(field) = st.top_mut() {
                    field.error = Some("Could not save the address".into());
                }
                return;
            }
            super::reset(st, Screen::Home(home::Home::ready(origin, nav)));
            // The check read the nav; the kept session is restored before Home's other reads.
            super::signin::restore(st);
        }
        Err(ReadError::NoAnswer) => field.error = Some(format!("Could not reach Yard at {origin}")),
        Err(ReadError::NotYard | ReadError::SignIn) => {
            field.error = Some("That address did not answer as Yard".into());
        }
    }
}

/// The field, holding the kept origin. The kept origin changes only when a new one passes.
pub(crate) fn change_address(st: &mut State) {
    st.attempt += 1;
    let kept = st.kept().unwrap_or_default();
    super::push(st, Screen::Field(Field::new(kept)));
}

pub(crate) fn view(field: &Field, k: &Kit, back: bool, _device: &Device) -> El {
    let input = TextInput::new(&field.edit)
        .selection_color(crate::ui::theme::selection(k))
        .placeholder("yard.example.ts.net")
        .label("Console address")
        .width(None)
        .invalid(field.error.is_some())
        .read_only(field.checking)
        .on_edit_opt(|st: &mut State| match st.top_mut() {
            Screen::Field(field) => Some(&mut field.edit),
            // Rune may ask after the screen has gone (t-1177): the event is dropped.
            _ => None,
        })
        .on_submit(submit)
        .build(k)
        .key("address");
    let connect = Button::new(if field.checking {
        "Connecting"
    } else {
        "Connect"
    })
    .variant(ButtonVariant::Contrast)
    .disabled(field.checking)
    .on_press(submit)
    .build(k)
    .key("connect");
    let mut page = col()
        .w_full()
        .max_w(420.0)
        .gap(12.0)
        .child(
            text("Yard")
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .wrap(),
        )
        .child(
            text("The console's address")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap(),
        )
        .child(input)
        .child(connect);
    if let Some(error) = &field.error {
        page = page.child(
            text(error.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .key("field-error"),
        );
    }
    col()
        .key("field")
        .w_full()
        .h_full()
        .padding(24.0)
        .center()
        .child(page)
        .children(back.then(|| super::icons::back(k).pin(Some(16.0), Some(16.0), None, None)))
}
