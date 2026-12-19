//! New channel (app.md, "New channel"): the sheet the "+" beside Home's Channels heading opens,
//! with the console's fields: a name, a scope and, when the owner picks one, a keeper. It sends
//! `POST /api/works` (`client::works`), signed when a keeper is picked. A refusal shows the
//! console's words in the sheet; a channel opened closes the sheet, joins Home's list and is
//! opened.

use std::sync::Arc;

use rune::{El, ScrollSpec, TextEdit, col, row};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};

use super::channel::{self, Place};
use super::settings::{self, line, note};
use super::{Device, Screen, State, home};
use crate::client::picture::WriteError;
use crate::client::topics::Channel;
use crate::client::works::{self, Opened};

pub struct NewChannel {
    pub name: TextEdit,
    pub scope: TextEdit,
    /// The roles a keeper is picked from, as `(role, name)`.
    roles: Vec<(String, String)>,
    /// The keeper picked; `None` opens a channel with no keeper.
    pub keeper: Option<String>,
    pub busy: bool,
    /// What the console or the sheet said of the last press.
    pub line: Option<String>,
}

/// Opens the sheet over the screen drawn.
pub fn open(st: &mut State) {
    let roles = home::role_names(st)
        .into_iter()
        .map(|r| {
            let name = home::name(&r);
            (r, name)
        })
        .collect();
    let sheet = NewChannel {
        name: TextEdit::default(),
        scope: TextEdit::default(),
        roles,
        keeper: None,
        busy: false,
        line: None,
    };
    super::push(st, Screen::NewChannel(sheet));
}

fn find(st: &mut State, id: u64) -> Option<&mut NewChannel> {
    match st.screens.iter_mut().find(|(i, _)| *i == id) {
        Some((_, Screen::NewChannel(s))) => Some(s),
        _ => None,
    }
}

type Job = Arc<dyn Fn(&dyn crate::client::Fetch, &str) -> Result<Opened, WriteError> + Send + Sync>;

/// The console's `oneLine`: not empty, no line break, at most 140 UTF-8 bytes.
fn one_line(s: &str) -> bool {
    !s.is_empty() && !s.contains('\n') && s.len() <= 140
}

/// Open: the console's own checks before sending, as its form makes them, then the write.
fn confirm(st: &mut State) {
    let id = *st.nav.top();
    let passkey = st.passkey.clone();
    let Some(s) = find(st, id).filter(|s| !s.busy) else {
        return;
    };
    let name = s.name.text.trim().to_owned();
    let scope = s.scope.text.trim().to_owned();
    if !one_line(&name) {
        s.line = Some("Give it a name of one line".into());
        return;
    }
    if !one_line(&scope) {
        s.line = Some("Say in one line what belongs in it".into());
        return;
    }
    let keeper = s.keeper.clone();
    s.busy = true;
    s.line = Some("Sending".into());
    let job: Job = Arc::new(move |f, o| works::open(f, &*passkey, o, &name, &scope, keeper.as_deref()));
    dispatch(st, id, job, false);
}

/// Sends `job`, and once more after a sign-in when the console asks for one.
fn dispatch(st: &mut State, id: u64, job: Job, again: bool) {
    let Some(origin) = st.kept() else {
        return landed(st, id, Err(WriteError::NoAnswer));
    };
    let held = Arc::clone(&job);
    let started = super::run(
        st,
        move |f| held(f, &origin),
        move |st, answer, _| match answer {
            Err(WriteError::SignIn) if !again => {
                let then: super::signin::Again = Box::new(move |st, signed| {
                    if signed {
                        dispatch(st, id, job, true);
                    } else {
                        landed(st, id, Err(WriteError::SignIn));
                    }
                });
                super::signin::refused(st, then);
            }
            answer => landed(st, id, answer),
        },
    );
    if !started {
        landed(st, id, Err(WriteError::NoAnswer));
    }
}

fn landed(st: &mut State, id: u64, answer: Result<Opened, WriteError>) {
    let Some(s) = find(st, id) else { return };
    s.busy = false;
    let opened = match answer {
        Ok(o) => o,
        Err(e) => {
            s.line = Some(e.line());
            return;
        }
    };
    let name = s.name.text.trim().to_owned();
    // The nav calls a channel with a keeper a stream (console-api.md, The nav read).
    let kind = if s.keeper.is_some() { "stream" } else { "work" };
    if *st.nav.top() == id {
        super::back(st);
    }
    home::add_work(st, &opened.slug, &name, kind);
    home::refresh(st);
    channel::open(st, Place::Channel(Channel::Work(opened.slug), name));
}

pub fn view(s: &NewChannel, k: &Kit, back: bool, _device: &Device) -> El {
    let field = |edit: &TextEdit, label: &str, key: &str, pick: fn(&mut NewChannel) -> &mut TextEdit| {
        col().w_full().px(16.0).pt(8.0).child(
            TextInput::new(edit)
                .label(label)
                .width(None)
                .read_only(s.busy)
                .on_edit(move |st: &mut State| match st.top_mut() {
                    Screen::NewChannel(s) => pick(s),
                    _ => unreachable!("the field is drawn only on its screen"),
                })
                .build(k)
                .key(key.to_owned()),
        )
    };
    let mut body = col()
        .w_full()
        .pt(8.0)
        .pb(16.0)
        .child(note("Something that ends, such as a design being built. It holds threads.", k))
        .child(field(&s.name, "Name", "new-channel-name", |s| &mut s.name))
        .child(field(&s.scope, "Scope: one line saying what belongs in it", "new-channel-scope", |s| {
            &mut s.scope
        }))
        .child(settings::heading("Keeper", k))
        .child(note(
            "The role that looks after its threads, and moves one out when it stops being routine. \
             A channel with a keeper keeps its threads out of your lists unless one needs you.",
            k,
        ));
    let picks = std::iter::once((None, "No keeper".to_owned()))
        .chain(s.roles.iter().map(|(r, n)| (Some(r.clone()), n.clone())));
    for (role, name) in picks {
        let picked = s.keeper == role;
        let shown = if picked { format!("✓ {name}") } else { name };
        let key = format!("keeper-{}", role.as_deref().unwrap_or("none"));
        body = body.child(line(key, &shown, None, false, k).on_press(move |st: &mut State| {
            if let Screen::NewChannel(s) = st.top_mut()
                && !s.busy
            {
                s.keeper = role.clone();
            }
        }));
    }
    body = body.child(
        row().px(16.0).pt(12.0).child(
            Button::new("Open")
                .variant(ButtonVariant::Contrast)
                .disabled(s.busy)
                .on_press(confirm)
                .build(k)
                .key("new-channel-open"),
        ),
    );
    if let Some(l) = &s.line {
        body = body.child(note(l.clone(), k).key("new-channel-line"));
    }
    col()
        .key("new-channel")
        .w_full()
        .h_full()
        .child(settings::head("New channel", back, k))
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(body))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use serde_json::{Value, json};

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{KEPT, MAC, PHONE, compare, has, home_and_beside_settled, kept, read, runtime, texts, until};

    fn settled(st: &State) -> bool {
        !matches!(st.top(), Screen::NewChannel(s) if s.busy)
    }

    fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_and_beside_settled(size.0));
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        assert!(has(rt, key), "no {key}: {:?}", texts(rt));
        rt.click(key);
        rt.frame(1.0 / 60.0);
        until(rt, settled);
        rt.frame(1.0 / 60.0);
    }

    fn type_in(rt: &mut Runtime<State>, name: &str, scope: &str) {
        let (name, scope) = (name.to_owned(), scope.to_owned());
        rt.update(move |st, _| {
            if let Screen::NewChannel(s) = st.top_mut() {
                s.name.text = name;
                s.scope.text = scope;
            }
        });
        rt.frame(1.0 / 60.0);
    }

    fn shows(rt: &Runtime<State>, words: &str) -> bool {
        texts(rt).iter().any(|t| t == words)
    }

    fn sent(fake: &Fake) -> Vec<Value> {
        fake.written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with("/api/works"))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect()
    }

    /// The nav fixture with `slug` added, as the console's read gives it once the channel is open.
    fn nav_with(slug: &str, name: &str) -> String {
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
        nav["works"].as_array_mut().unwrap().push(json!({
            "slug": slug, "name": name, "scope": "Notes for release 2.", "keeper": null, "kind": "work",
            "open": 0, "needs_you": 0, "unread": 0, "last_at": null, "hidden": false
        }));
        nav.to_string()
    }

    fn open_channel(rt: &mut Runtime<State>) -> Option<String> {
        read(rt, |st| {
            st.screens.iter().rev().find_map(|(_, s)| match s {
                Screen::Channel(c) => match &c.place {
                    Place::Channel(Channel::Work(slug), _) => Some(slug.clone()),
                    _ => None,
                },
                _ => None,
            })
        })
    }

    #[test]
    fn the_plus_beside_channels_opens_the_sheet_and_a_channel_it_opens_is_listed_and_selected() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true,"text":"Channel Release 2 opened","slug":"release-2"}"#);
        fake.after_write("POST /api/works", "/api/nav", nav_with("release-2", "Release 2"));
        let mut rt = home(&fake, MAC);
        assert!(!has(&rt, "channel-release-2"));
        click(&mut rt, "channels-new");
        assert!(has(&rt, "new-channel"));
        compare(&mut rt, "new-channel-mac");
        type_in(&mut rt, "Release 2", "Notes for release 2.");
        click(&mut rt, "new-channel-open");
        assert_eq!(sent(&fake), [json!({"name": "Release 2", "scope": "Notes for release 2."})]);
        assert!(fake.challenges().is_empty(), "with no keeper it is a session write");
        until(&mut rt, |st| !matches!(st.top(), Screen::NewChannel(_)));
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "new-channel"), "the sheet closes");
        assert!(has(&rt, "channel-release-2"), "the channel is in the list: {:?}", texts(&rt));
        assert_eq!(open_channel(&mut rt).as_deref(), Some("release-2"), "and it is selected");
    }

    #[test]
    fn on_the_phone_a_keeper_picked_goes_signed_and_the_new_channel_opens() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true,"text":"Channel Flakes opened","slug":"flakes"}"#);
        let mut rt = home(&fake, PHONE);
        click(&mut rt, "channels-new");
        compare(&mut rt, "new-channel-phone");
        type_in(&mut rt, "Flakes", "Flaky tests.");
        click(&mut rt, "keeper-surveyor");
        assert!(shows(&rt, "✓ Surveyor"));
        click(&mut rt, "new-channel-open");
        assert_eq!(sent(&fake), [json!({"name": "Flakes", "scope": "Flaky tests.", "keeper": "surveyor"})]);
        let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
        assert_eq!(asked["path"], "/api/works");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        assert_eq!(open_channel(&mut rt).as_deref(), Some("flakes"));
    }

    #[test]
    fn a_refused_name_shows_the_consoles_words_in_the_sheet() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(409, r#"{"ok":false,"error":"slug eval is taken: a channel has it"}"#);
        let mut rt = home(&fake, PHONE);
        click(&mut rt, "channels-new");
        type_in(&mut rt, "Eval", "Measuring.");
        click(&mut rt, "new-channel-open");
        assert!(has(&rt, "new-channel"), "the sheet stays open");
        assert!(shows(&rt, "Not sent: slug eval is taken: a channel has it"), "{:?}", texts(&rt));
        compare(&mut rt, "new-channel-refused-phone");
    }

    #[test]
    fn a_blank_name_or_scope_is_refused_before_anything_is_sent() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        click(&mut rt, "channels-new");
        click(&mut rt, "new-channel-open");
        assert!(shows(&rt, "Give it a name of one line"));
        type_in(&mut rt, "Release 2", "  ");
        click(&mut rt, "new-channel-open");
        assert!(shows(&rt, "Say in one line what belongs in it"));
        assert!(sent(&fake).is_empty());
    }

    #[test]
    fn a_name_or_scope_over_140_bytes_is_refused_by_its_own_words_as_the_console_does() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        click(&mut rt, "channels-new");
        // 70 two-byte letters are 140 bytes and pass; 71 are 142 bytes though only 71 characters.
        let ok = "é".repeat(70);
        let long = "é".repeat(71);
        type_in(&mut rt, &long, "Measuring.");
        click(&mut rt, "new-channel-open");
        assert!(shows(&rt, "Give it a name of one line"), "{:?}", texts(&rt));
        type_in(&mut rt, "Eval", &long);
        click(&mut rt, "new-channel-open");
        assert!(shows(&rt, "Say in one line what belongs in it"), "{:?}", texts(&rt));
        assert!(sent(&fake).is_empty());
        type_in(&mut rt, &ok, &ok);
        click(&mut rt, "new-channel-open");
        assert_eq!(sent(&fake).len(), 1, "140 bytes is sent");
    }

    #[test]
    fn on_the_mac_the_plus_shows_while_the_channels_are_hovered_and_the_phone_always_draws_it() {
        let fake = Arc::new(Fake::console());
        let opacity = |rt: &Runtime<State>| {
            rt.elements().into_iter().find(|e| e.key.as_deref() == Some("channels-new")).map(|e| e.opacity)
        };
        let mut rt = home(&fake, MAC);
        rt.pointer_move(1.0, 1.0);
        until(&mut rt, |_| true);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(opacity(&rt), Some(0.0), "not drawn at rest");
        let [x, y, w, h] = {
            let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("channel-general")).unwrap();
            e.rect
        };
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(opacity(&rt), Some(1.0), "drawn while a channel row is hovered");
        let phone = home(&fake, PHONE);
        assert_eq!(opacity(&phone), Some(1.0));
        // A Mac window under 900 points draws the phone's layout but has a pointer: still hover-only.
        let mut narrow = home(&fake, (700.0, 800.0));
        narrow.pointer_move(1.0, 1.0);
        for _ in 0..30 {
            narrow.frame(1.0 / 60.0);
        }
        assert_eq!(opacity(&narrow), Some(0.0), "a narrow Mac window hides it at rest");
    }
}
