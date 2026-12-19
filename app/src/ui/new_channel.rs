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
    /// The slug and the name of the last post that got no answer, or that made the channel while
    /// another screen covered the sheet: a send for that same slug reads the channel back first
    /// and opens it under the name first sent. Editing the name to another slug makes it a new
    /// request.
    unanswered: Option<(String, String)>,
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
    let sheet = NewChannel { name: TextEdit::new(String::new()), scope: TextEdit::new(String::new()), error: None, sending: false, unanswered: None };
    super::push(st, Screen::NewChannel(sheet));
}

/// The sheet `id`, while it is still open: a late answer belongs to the sheet that sent it, not
/// to whatever screen is on top by then.
fn sheet(st: &mut State, id: u64) -> Option<&mut NewChannel> {
    if !st.nav.entries().contains(&id) {
        return None;
    }
    st.screens.iter_mut().find_map(|(i, s)| match s {
        Screen::NewChannel(s) if *i == id => Some(s),
        _ => None,
    })
}

/// The slug the console makes from `name`: lower case, each run of other characters a `-`.
fn slug(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    words.join("-")
}

#[cfg(test)]
thread_local! {
    /// How many answers `done` has handled on this thread; lets a test wait for one.
    static DONE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// What a send came to.
enum Outcome {
    /// The channel exists, made by this send or found by its slug.
    Made,
    /// Not made, and the console's answer says why.
    Failed(WriteError),
    /// Not made as far as a read-back can tell, but the post got no answer: Retry reads back first.
    NotSent,
    /// The post got no answer and the read-back got none either.
    Maybe,
}

enum Found {
    Yes,
    No,
    Unknown,
}

/// Reads the channel back by its slug (`GET /api/works/{slug}/shelf`: 200 when it exists, 404
/// when not; D-309-1).
fn read_back(fetch: &dyn crate::client::Fetch, origin: &str, slug: &str) -> Found {
    if slug.is_empty() {
        return Found::No;
    }
    match fetch.get(&format!("{origin}/api/works/{slug}/shelf")) {
        Ok(a) if a.status == 200 => Found::Yes,
        Ok(a) if a.status == 404 => Found::No,
        _ => Found::Unknown,
    }
}

/// The post, with the read-back rule of D-309-1: after a send that got no answer the read-back
/// comes first (found: opens it), then the post, whose 409 opens the channel too.
fn send(fetch: &dyn crate::client::Fetch, origin: &str, name: &str, body: &str, unanswered: bool) -> Outcome {
    let slug = slug(name);
    if unanswered {
        match read_back(fetch, origin, &slug) {
            Found::Yes => return Outcome::Made,
            // No read-back either: still post, where a 409 says the channel exists.
            Found::Unknown | Found::No => {}
        }
    }
    let post = fetch
        .send_with(Method::Json, &format!("{origin}/api/works"), body.as_bytes(), &[])
        .map_err(|_| WriteError::NoAnswer);
    match post {
        Ok(answer) if unanswered && answer.status == 409 => Outcome::Made,
        Ok(answer) => match picture::read_reply(answer) {
            Ok(_) => Outcome::Made,
            Err(e) => Outcome::Failed(e),
        },
        Err(_) => match read_back(fetch, origin, &slug) {
            Found::Yes => Outcome::Made,
            Found::No => Outcome::NotSent,
            Found::Unknown => Outcome::Maybe,
        },
    }
}

/// Checks the two lines as the console does (one line each, not blank, at most 140 bytes) and
/// sends them; `again` when it is the one sent by itself after sign-in.
fn create(st: &mut State, again: bool) {
    let id = *st.nav.top();
    create_at(st, id, again);
}

fn create_at(st: &mut State, id: u64, again: bool) {
    let Some(origin) = st.kept() else { return };
    let Some(s) = sheet(st, id).filter(|s| !s.sending) else { return };
    let (name, scope) = (s.name.text.trim().to_owned(), s.scope.text.trim().to_owned());
    let bad = |v: &str| v.is_empty() || v.len() > 140 || v.contains('\n');
    if bad(&name) || bad(&scope) {
        s.error = Some("A name and a scope, each one line of at most 140 bytes".into());
        return;
    }
    (s.sending, s.error) = (true, None);
    let held = s.unanswered.clone().filter(|(held, _)| *held == slug(&name));
    let unanswered = held.is_some();
    // A channel found by a retry is the one the first send made: it keeps that name.
    let title = held.map_or_else(|| name.clone(), |(_, first)| first);
    let body = json!({ "name": name, "scope": scope }).to_string();
    let sent = name;
    let work = move |fetch: &dyn crate::client::Fetch| send(fetch, &origin, &sent, &body, unanswered);
    let started = super::run(st, work, move |st, outcome, _: &mut Tx| done(st, id, title, outcome, again));
    if !started {
        done(st, id, String::new(), Outcome::Failed(WriteError::NoAnswer), again);
    }
}

fn done(st: &mut State, id: u64, name: String, outcome: Outcome, again: bool) {
    #[cfg(test)]
    DONE.with(|n| n.set(n.get() + 1));
    let open = match sheet(st, id) {
        Some(s) => {
            s.sending = false;
            true
        }
        None => false,
    };
    match outcome {
        Outcome::Made => {
            let on_top = open && *st.nav.top() == id;
            if on_top {
                super::back(st);
            }
            home::refresh(st);
            if on_top {
                channel::open(st, Place::Channel(Channel::Work(slug(&name)), name));
            } else if let Some(s) = sheet(st, id) {
                // Another screen covers the sheet: it opens nothing over that screen, and Create
                // finds the channel by its slug.
                s.unanswered = Some((slug(&name), name));
                s.error = Some("The channel was made. Create opens it.".into());
            }
        }
        Outcome::Failed(WriteError::SignIn) if open && !again => {
            let then: super::signin::Again = Box::new(move |st, signed| match signed {
                true => create_at(st, id, true),
                false => said(st, id, WriteError::SignIn.line()),
            });
            super::signin::refused(st, then);
        }
        Outcome::Failed(e) => said(st, id, e.line()),
        Outcome::NotSent => {
            if let Some(s) = sheet(st, id) {
                s.unanswered = Some((slug(&name), name));
            }
            said(st, id, WriteError::NoAnswer.line());
        }
        Outcome::Maybe => {
            if let Some(s) = sheet(st, id) {
                s.unanswered = Some((slug(&name), name));
            }
            said(st, id, "Yard did not answer; the channel may have been made".into());
        }
    }
}

fn said(st: &mut State, id: u64, line: String) {
    if let Some(s) = sheet(st, id) {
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

    fn find(st: &mut State) -> Option<&mut NewChannel> {
        match st.top_mut() {
            Screen::NewChannel(s) => Some(s),
            _ => None,
        }
    }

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

    /// The sheet open over Home with its fields filled.
    fn sheet_ready(fake: &Arc<Fake>) -> rune::Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st));
        rt.frame(1.0 / 60.0);
        fill(&mut rt, "Fiber cutover", "Again.");
        rt
    }

    fn posts(fake: &Fake) -> usize {
        fake.written().iter().filter(|(_, u, _)| u.ends_with("/api/works")).count()
    }

    #[test]
    fn no_answer_and_the_channel_is_found_by_its_slug_opens_it() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.serve("/api/works/fiber-cutover/shelf", "{}");
        let mut rt = sheet_ready(&fake);
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
    }

    #[test]
    fn no_answer_and_no_such_channel_keeps_the_form_with_not_sent() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
        let mut rt = sheet_ready(&fake);
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if !s.sending));
        assert!(texts(&rt).contains(&"Not sent: Yard did not answer".to_owned()), "{:?}", texts(&rt));
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if s.name.text == "Fiber cutover")), "the form is kept");
    }

    #[test]
    fn no_answer_and_no_read_back_says_it_may_have_been_made_and_retry_reads_back_first() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.fail_reads("/api/works/", Some(0));
        let mut rt = sheet_ready(&fake);
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if !s.sending));
        assert!(texts(&rt).contains(&"Yard did not answer; the channel may have been made".to_owned()), "{:?}", texts(&rt));
        assert_eq!(posts(&fake), 1);
        // The console is back, and the channel was made: Retry finds it and posts nothing.
        fake.fail_reads("/api/works/", None);
        fake.serve("/api/works/fiber-cutover/shelf", "{}");
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        assert_eq!(posts(&fake), 1, "Retry read back before it posted");
    }

    #[test]
    fn a_slug_conflict_after_no_answer_opens_the_existing_channel() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
        let mut rt = sheet_ready(&fake);
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if !s.sending));
        // It was made after all, and the retry's read-back is told so only by the conflict.
        // The read-back still says 404 (or says nothing): the 409 alone opens the channel.
        fake.answer_writes(409, r#"{"ok": false, "error": "fiber-cutover exists"}"#);
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        assert_eq!(posts(&fake), 1, "the first post never arrived; the retry posted and got the conflict");
    }

    #[test]
    fn a_retry_whose_read_back_gets_no_answer_still_posts_and_a_conflict_opens_the_channel() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.fail_reads("/api/works/", Some(0));
        let mut rt = sheet_ready(&fake);
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if !s.sending));
        // The read-back stays down; the post is answered with the conflict.
        fake.lose_writes(false);
        fake.answer_writes(409, r#"{"ok": false, "error": "fiber-cutover exists"}"#);
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        assert_eq!(posts(&fake), 2, "the retry posted despite the failed read-back");
    }

    #[test]
    fn editing_the_name_after_no_answer_is_a_new_request_not_a_read_back_of_the_old_one() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
        let mut rt = sheet_ready(&fake);
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if !s.sending));
        // Another name whose slug already exists: it must be posted, not read back and opened.
        fake.answer_writes(200, r#"{"ok": true}"#);
        fake.serve("/api/works/other/shelf", "{}");
        fill(&mut rt, "Other", "Again.");
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        assert_eq!(posts(&fake), 1, "the new name was posted");
    }

    #[test]
    fn a_channel_made_under_another_screen_is_opened_by_create_after_back() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet_ready(&fake);
        fake.hold_writes();
        rt.click("new-channel-create");
        until(&mut rt, |_| fake.written().iter().any(|(_, u, _)| u.ends_with("/api/works")));
        // Search is opened over the sheet before the answer comes.
        rt.update(|st, _| crate::ui::search::open(st));
        rt.frame(1.0 / 60.0);
        let done_before = DONE.with(|n| n.get());
        fake.release_writes();
        let start = std::time::Instant::now();
        while DONE.with(|n| n.get()) == done_before {
            rt.frame(1.0 / 60.0);
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "the answer never landed");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        rt.frame(1.0 / 60.0);
        assert!(matches!(rt.state.top(), Screen::Search(_)), "nothing opens over Search");
        rt.update(|st, _| crate::ui::back(st));
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"The channel was made. Create opens it.".to_owned()), "{:?}", texts(&rt));
        // Create reads the channel back by its slug and opens it, posting nothing more.
        fake.serve("/api/works/fiber-cutover/shelf", "{}");
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        assert_eq!(posts(&fake), 1);
    }

    #[test]
    fn a_channel_found_after_a_retry_with_the_name_edited_keeps_the_name_first_sent() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.fail_reads("/api/works/", Some(0));
        let mut rt = sheet_ready(&fake);
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if !s.sending));
        // Same slug, other capitals; the read-back finds the channel the first send made.
        fake.fail_reads("/api/works/", None);
        fake.serve("/api/works/fiber-cutover/shelf", "{}");
        fill(&mut rt, "FIBER CUTOVER", "Again.");
        rt.click("new-channel-create");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
        let place = read(&mut rt, |st| match st.top() {
            Screen::Channel(c) => c.place.clone(),
            _ => unreachable!(),
        });
        assert_eq!(place, Place::Channel(Channel::Work("fiber-cutover".into()), "Fiber cutover".into()));
    }

    #[test]
    fn an_answer_for_a_closed_sheet_does_not_touch_the_screen_on_top() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet_ready(&fake);
        fake.hold_writes();
        rt.click("new-channel-create");
        until(&mut rt, |_| fake.written().iter().any(|(_, u, _)| u.ends_with("/api/works")));
        // Back out of the sheet, and open a second one with a draft.
        rt.click("back");
        rt.frame(1.0 / 60.0);
        rt.update(|st, _| open(st));
        rt.frame(1.0 / 60.0);
        fill(&mut rt, "Second", "Draft.");
        let depth = read(&mut rt, State::depth);
        let done_before = DONE.with(|n| n.get());
        fake.release_writes();
        let start = std::time::Instant::now();
        while DONE.with(|n| n.get()) == done_before {
            rt.frame(1.0 / 60.0);
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "the answer never landed");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        rt.frame(1.0 / 60.0);
        assert_eq!(read(&mut rt, State::depth), depth);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if s.name.text == "Second" && !s.sending)), "the second form keeps its draft");
    }
}
