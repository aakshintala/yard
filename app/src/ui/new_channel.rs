//! The new-channel sheet (console-api.md, "A new channel" and "Home's channels"): a name and a
//! scope, sent as `POST /api/works` with no keeper, a session write. Opened from the "+" beside
//! Home's and the left column's "Channels" heading, which [`heading`] draws.
//!
//! A channel that is made opens over Home, which reads its lists again.

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};
use serde_json::json;

use super::channel::{self, Place};
use super::settings::head;
use super::{Device, Screen, State, home};
use crate::client::Method;
use crate::client::picture::{self, WriteError};
use crate::client::topics::Channel;

pub struct NewChannel {
    name: TextEdit,
    scope: TextEdit,
    /// The one line under the fields: what was wrong, or why the console refused it.
    error: Option<String>,
    sending: bool,
}

/// "Channels" with its "+", named "New channel". The page draws the Mac's "+" only while the
/// column is hovered; the app draws it always, as the phone does (app.md, The page in the app).
pub(super) fn heading(k: &Kit) -> El {
    let plus = Button::new("+")
        .variant(ButtonVariant::Ghost)
        .on_press(open)
        .build(k)
        .key("channels-new")
        .label("New channel");
    row()
        .w_full()
        .center_y()
        .pr(8.0)
        .child(home::heading("Channels", k).grow(1.0))
        .child(plus)
}

pub fn open(st: &mut State) {
    let sheet = NewChannel { name: TextEdit::new(String::new()), scope: TextEdit::new(String::new()), error: None, sending: false };
    super::push(st, Screen::NewChannel(sheet));
}

fn find(st: &mut State) -> Option<&mut NewChannel> {
    match st.top_mut() {
        Screen::NewChannel(s) => Some(s),
        _ => None,
    }
}

/// The slug the console makes from `name`: lower case, each run of other characters a `-`.
fn slug(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    words.join("-")
}

/// Checks the two lines as the console does (one line each, not blank, at most 140 bytes) and
/// sends them; `again` when it is the one sent by itself after sign-in.
fn create(st: &mut State, again: bool) {
    let Some(origin) = st.kept() else { return };
    let Some(s) = find(st).filter(|s| !s.sending) else { return };
    let (name, scope) = (s.name.text.trim().to_owned(), s.scope.text.trim().to_owned());
    let bad = |v: &str| v.is_empty() || v.len() > 140 || v.contains('\n');
    if bad(&name) || bad(&scope) {
        s.error = Some("A name and a scope, each one line of at most 140 bytes".into());
        return;
    }
    (s.sending, s.error) = (true, None);
    let url = format!("{origin}/api/works");
    let body = json!({ "name": name, "scope": scope }).to_string();
    let work = move |fetch: &dyn crate::client::Fetch| picture::write(fetch, Method::Json, &url, body.as_bytes());
    let started = super::run(st, work, move |st, answer, _: &mut Tx| done(st, name, answer.map(|_| ()), again));
    if !started {
        done(st, String::new(), Err(WriteError::NoAnswer), again);
    }
}

fn done(st: &mut State, name: String, answer: Result<(), WriteError>, again: bool) {
    if let Some(s) = find(st) {
        s.sending = false;
    }
    match answer {
        Ok(()) => {
            super::back(st);
            home::refresh(st);
            channel::open(st, Place::Channel(Channel::Work(slug(&name)), name));
        }
        Err(WriteError::SignIn) if !again => {
            let then: super::signin::Again = Box::new(move |st, signed| match signed {
                true => create(st, true),
                false => said(st, WriteError::SignIn.line()),
            });
            super::signin::refused(st, then);
        }
        Err(e) => said(st, e.line()),
    }
}

fn said(st: &mut State, line: String) {
    if let Some(s) = find(st) {
        s.error = Some(line);
    }
}

fn field(edit: &TextEdit, label: &str, key: &str, second: bool, s: &NewChannel, k: &Kit) -> El {
    TextInput::new(edit)
        .label(label)
        .placeholder(label)
        .width(None)
        .read_only(s.sending)
        .on_edit(move |st: &mut State| match st.top_mut() {
            Screen::NewChannel(s) => match second {
                true => &mut s.scope,
                false => &mut s.name,
            },
            _ => unreachable!("the fields are drawn only on their sheet"),
        })
        .on_submit(|st: &mut State, _: &mut Tx| create(st, false))
        .build(k)
        .key(key)
}

pub fn view(s: &NewChannel, k: &Kit, back: bool, _device: &Device) -> El {
    let send = Button::new(if s.sending { "Creating" } else { "Create" })
        .variant(ButtonVariant::Contrast)
        .disabled(s.sending)
        .on_press(|st: &mut State| create(st, false))
        .build(k)
        .key("new-channel-create");
    let mut body = col()
        .w_full()
        .px(16.0)
        .gap(12.0)
        .child(field(&s.name, "Name", "new-channel-name", false, s, k))
        .child(field(&s.scope, "Scope", "new-channel-scope", true, s, k))
        .child(send);
    if let Some(error) = &s.error {
        body = body.child(text(error.clone()).font(k.ty.ui).color(k.c.text_base).wrap().key("new-channel-error"));
    }
    col().key("new-channel").w_full().h_full().child(head("New channel", back, k)).child(body)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{KEPT, MAC, PHONE, compare, has, home_settled, kept, read, runtime, texts, until};

    /// The two fields, as typed.
    fn fill(rt: &mut rune::Runtime<State>, name: &'static str, scope: &'static str) {
        rt.update(move |st, _| {
            let s = find(st).expect("the sheet");
            (s.name, s.scope) = (TextEdit::new(name.to_owned()), TextEdit::new(scope.to_owned()));
        });
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn the_plus_opens_the_sheet_which_makes_the_channel_and_opens_it() {
        for size in [PHONE, MAC] {
            let fake = Arc::new(Fake::console());
            let mut rt = runtime(&fake, kept(KEPT), size);
            rt.update(|st, _| home::refresh(st));
            until(&mut rt, home_settled);
            rt.click("channels-new");
            rt.frame(1.0 / 60.0);
            assert!(has(&rt, "new-channel"), "{size:?}");
            rt.click("new-channel-create");
            rt.frame(1.0 / 60.0);
            assert!(has(&rt, "new-channel-error"), "a blank name is not sent");
            compare(&mut rt, if size == PHONE { "new-channel-phone" } else { "new-channel-mac" });
            fill(&mut rt, "Fiber Cutover!", "Moving fiber.");
            rt.click("new-channel-create");
            until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
            let place = read(&mut rt, |st| match st.top() {
                Screen::Channel(c) => c.place.clone(),
                _ => unreachable!(),
            });
            assert_eq!(place, Place::Channel(Channel::Work("fiber-cutover".into()), "Fiber Cutover!".into()));
            let sent = fake.written().into_iter().find(|(_, u, _)| u.ends_with("/api/works")).expect("sent");
            assert_eq!(serde_json::from_slice::<serde_json::Value>(&sent.2).unwrap(), json!({"name": "Fiber Cutover!", "scope": "Moving fiber."}));
        }
    }

    #[test]
    fn a_refusal_is_shown_on_the_sheet() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(409, r#"{"ok": false, "error": "fiber-cutover exists"}"#);
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st));
        rt.frame(1.0 / 60.0);
        fill(&mut rt, "Fiber cutover", "Again.");
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if !s.sending));
        assert!(texts(&rt).contains(&"Not sent: fiber-cutover exists".to_owned()), "{:?}", texts(&rt));
    }
}
