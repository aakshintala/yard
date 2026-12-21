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
    /// The slug and the name of the last post that got no answer, or that made the channel while
    /// another screen covered the sheet: an Open for that same slug reads the channel back first
    /// and opens it under the name first sent. Editing the name to another slug makes it a new
    /// request (D-309-1).
    unanswered: Option<(String, String)>,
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
        unanswered: None,
    };
    super::push(st, Screen::NewChannel(sheet));
}

/// The sheet `id`, while it is still open: a late answer belongs to the sheet that sent it, not
/// to whatever screen is on top by then.
fn find(st: &mut State, id: u64) -> Option<&mut NewChannel> {
    if !st.nav.entries().contains(&id) {
        return None;
    }
    match st.screens.iter_mut().find(|(i, _)| *i == id) {
        Some((_, Screen::NewChannel(s))) => Some(s),
        _ => None,
    }
}

#[cfg(test)]
thread_local! {
    /// How many answers `landed` has handled on this thread; lets a test wait for one.
    static DONE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// What a send came to.
enum Outcome {
    /// The channel exists, made by this send or found by its slug.
    Made(Opened),
    /// Not made, and the console's answer says why.
    Failed(WriteError),
    /// Not made as far as a read-back can tell, but the post got no answer: Open reads back first.
    NotSent,
    /// The post got no answer and the read-back got none either.
    Maybe,
}

type Job = Arc<dyn Fn(&dyn crate::client::Fetch, &str) -> Outcome + Send + Sync>;

/// The console's `oneLine`: not empty, no line break, at most 140 UTF-8 bytes.
fn one_line(s: &str) -> bool {
    !s.is_empty() && !s.contains('\n') && s.len() <= 140
}

/// What reading the channel back by its slug found.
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
/// comes first (found: opens it), then the post, whose 409 opens the channel too; a post that gets
/// no answer is read back to tell whether it arrived.
fn send(
    fetch: &dyn crate::client::Fetch,
    passkey: &dyn crate::platform::Passkey,
    origin: &str,
    (name, scope, keeper): (&str, &str, Option<&str>),
    unanswered: bool,
) -> Outcome {
    let slug = works::slug_of(name);
    let found = |slug: &str| Opened { slug: slug.to_owned(), text: String::new() };
    if unanswered && matches!(read_back(fetch, origin, &slug), Found::Yes) {
        return Outcome::Made(found(&slug));
    }
    match works::open_again(fetch, passkey, origin, name, scope, keeper, unanswered) {
        Ok(opened) => Outcome::Made(opened),
        Err(WriteError::NoAnswer) => match read_back(fetch, origin, &slug) {
            Found::Yes => Outcome::Made(found(&slug)),
            Found::No => Outcome::NotSent,
            Found::Unknown => Outcome::Maybe,
        },
        Err(e) => Outcome::Failed(e),
    }
}

/// Open: the console's own checks before sending, as its form makes them, then the write.
fn confirm(st: &mut State) {
    let id = *st.nav.top();
    create_at(st, id);
}

fn create_at(st: &mut State, id: u64) {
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
    let held = s.unanswered.clone().filter(|(held, _)| *held == works::slug_of(&name));
    let unanswered = held.is_some();
    // A channel found by a retry is the one the first send made: it keeps that name.
    let title = held.map_or_else(|| name.clone(), |(_, first)| first);
    s.busy = true;
    s.line = Some("Sending".into());
    let job: Job = Arc::new(move |f, o| send(f, &*passkey, o, (&name, &scope, keeper.as_deref()), unanswered));
    dispatch(st, id, title, job, false);
}

/// Sends `job`, and once more after a sign-in when the console asks for one.
fn dispatch(st: &mut State, id: u64, title: String, job: Job, again: bool) {
    let Some(origin) = st.kept() else {
        return landed(st, id, title, Outcome::Failed(WriteError::NoAnswer));
    };
    let held = Arc::clone(&job);
    let named = title.clone();
    let started = super::run(
        st,
        move |f| held(f, &origin),
        move |st, outcome, _| {
            // Only the sheet that sent the create, open and on top, may prompt for a sign-in: a
            // closed or covered sheet drops the answer and sends nothing again.
            let asking = *st.nav.top() == id && find(st, id).is_some();
            match outcome {
            Outcome::Failed(WriteError::SignIn) if !again && asking => {
                let then: super::signin::Again = Box::new(move |st, signed| {
                    if signed && find(st, id).is_some() {
                        dispatch(st, id, title, job, true);
                    } else {
                        landed(st, id, title, Outcome::Failed(WriteError::SignIn));
                    }
                });
                super::signin::refused(st, then);
            }
            outcome => landed(st, id, title, outcome),
            }
        },
    );
    if !started {
        landed(st, id, named, Outcome::Failed(WriteError::NoAnswer));
    }
}

fn landed(st: &mut State, id: u64, title: String, outcome: Outcome) {
    #[cfg(test)]
    DONE.with(|n| n.set(n.get() + 1));
    let on_top = *st.nav.top() == id;
    let Some(s) = find(st, id) else {
        // The sheet was closed before the answer: it opens and prompts nothing, and Home reads
        // its lists again for a channel that was made.
        if matches!(outcome, Outcome::Made(_)) {
            home::refresh(st);
        }
        return;
    };
    s.busy = false;
    match outcome {
        Outcome::Made(opened) => {
            // The nav calls a channel with a keeper a stream (console-api.md, The nav read).
            let kind = if s.keeper.is_some() { "stream" } else { "work" };
            if on_top {
                super::back(st);
                home::add_work(st, &opened.slug, &title, kind);
                home::refresh(st);
                channel::open(st, Place::Channel(Channel::Work(opened.slug), title));
            } else {
                // Another screen covers the sheet: it opens nothing over that screen, and Open
                // finds the channel by its slug.
                s.unanswered = Some((works::slug_of(&title), title.clone()));
                s.line = Some("The channel was made. Open opens it.".into());
                home::add_work(st, &opened.slug, &title, kind);
                home::refresh(st);
            }
        }
        Outcome::Failed(e) => s.line = Some(e.line()),
        Outcome::NotSent => {
            s.unanswered = Some((works::slug_of(&title), title));
            s.line = Some(WriteError::NoAnswer.line());
        }
        Outcome::Maybe => {
            s.unanswered = Some((works::slug_of(&title), title));
            s.line = Some("Yard did not answer; the channel may have been made".into());
        }
    }
}

/// A field's text, by `pick`, or `None` once its sheet has gone (t-1255). Found by kind, not as
/// the top screen: a screen opened over the sheet leaves its focused field in the tree until the
/// next frame.
fn field_edit(st: &mut State, pick: fn(&mut NewChannel) -> &mut TextEdit) -> Option<&mut TextEdit> {
    st.screens.iter_mut().find_map(|(_, s)| match s {
        Screen::NewChannel(s) => Some(pick(s)),
        _ => None,
    })
}

pub fn view(s: &NewChannel, k: &Kit, back: bool, _device: &Device) -> El {
    let field = |edit: &TextEdit, label: &str, key: &str, pick: fn(&mut NewChannel) -> &mut TextEdit| {
        col().w_full().px(16.0).pt(8.0).child(
            TextInput::new(edit).selection_color(crate::ui::theme::selection(k))
                .label(label)
                .width(None)
                .read_only(s.busy)
                .on_edit_opt(move |st: &mut State| field_edit(st, pick))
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

    /// The sheet open over Home with its fields filled.
    fn sheet_ready(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = home(fake, PHONE);
        click(&mut rt, "channels-new");
        type_in(&mut rt, "Fiber cutover", "Again.");
        rt
    }

    fn posts(fake: &Fake) -> usize {
        fake.written().iter().filter(|(_, u, _)| u.ends_with("/api/works")).count()
    }

    fn on_the_sheet(rt: &mut Runtime<State>) {
        until(rt, |st| matches!(st.top(), Screen::NewChannel(s) if !s.busy));
    }

    fn on_a_channel(rt: &mut Runtime<State>) {
        until(rt, |st| matches!(st.top(), Screen::Channel(_)));
    }

    /// Waits for one more answer to land, whatever screen is on top.
    fn until_landed(rt: &mut Runtime<State>, before: u32) {
        let start = std::time::Instant::now();
        while DONE.with(|n| n.get()) == before {
            rt.frame(1.0 / 60.0);
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "the answer never landed");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn no_answer_and_the_channel_is_found_by_its_slug_opens_it() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.serve("/api/works/fiber-cutover/shelf", "{}");
        let mut rt = sheet_ready(&fake);
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
        assert_eq!(open_channel(&mut rt).as_deref(), Some("fiber-cutover"));
    }

    #[test]
    fn no_answer_and_no_such_channel_keeps_the_form_with_not_sent() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
        let mut rt = sheet_ready(&fake);
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        assert!(shows(&rt, "Not sent: Yard did not answer"), "{:?}", texts(&rt));
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if s.name.text == "Fiber cutover")), "the form is kept");
    }

    #[test]
    fn no_answer_and_no_read_back_says_it_may_have_been_made_and_retry_reads_back_first() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.fail_reads("/api/works/", Some(0));
        let mut rt = sheet_ready(&fake);
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        assert!(shows(&rt, "Yard did not answer; the channel may have been made"), "{:?}", texts(&rt));
        assert_eq!(posts(&fake), 1);
        // The console is back, and the channel was made: Retry finds it and posts nothing.
        fake.fail_reads("/api/works/", None);
        fake.serve("/api/works/fiber-cutover/shelf", "{}");
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
        assert_eq!(posts(&fake), 1, "Retry read back before it posted");
    }

    #[test]
    fn a_slug_conflict_after_no_answer_opens_the_existing_channel() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
        let mut rt = sheet_ready(&fake);
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        // It was made after all, and the retry's read-back is told so only by the conflict.
        fake.answer_writes(409, r#"{"ok": false, "error": "slug fiber-cutover is taken"}"#);
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
        assert_eq!(posts(&fake), 1, "the first post never arrived; the retry posted and got the conflict");
    }

    #[test]
    fn a_retry_whose_read_back_gets_no_answer_still_posts_and_a_conflict_opens_the_channel() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.fail_reads("/api/works/", Some(0));
        let mut rt = sheet_ready(&fake);
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        // The read-back stays down; the post is answered with the conflict.
        fake.lose_writes(false);
        fake.answer_writes(409, r#"{"ok": false, "error": "slug fiber-cutover is taken"}"#);
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
        assert_eq!(posts(&fake), 2, "the retry posted despite the failed read-back");
    }

    #[test]
    fn a_slug_conflict_on_a_first_send_is_a_refusal() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(409, r#"{"ok": false, "error": "slug fiber-cutover is taken"}"#);
        let mut rt = sheet_ready(&fake);
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        assert!(shows(&rt, "Not sent: slug fiber-cutover is taken"), "{:?}", texts(&rt));
    }

    #[test]
    fn editing_the_name_after_no_answer_is_a_new_request_not_a_read_back_of_the_old_one() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
        let mut rt = sheet_ready(&fake);
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        // Another name whose slug already exists: it must be posted, not read back and opened.
        fake.answer_writes(200, r#"{"ok": true}"#);
        fake.serve("/api/works/other/shelf", "{}");
        type_in(&mut rt, "Other", "Again.");
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
        assert_eq!(posts(&fake), 1, "the new name was posted");
    }

    #[test]
    fn a_channel_made_under_another_screen_is_opened_by_open_after_back() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet_ready(&fake);
        fake.hold_writes();
        rt.click("new-channel-open");
        until(&mut rt, |_| fake.written().iter().any(|(_, u, _)| u.ends_with("/api/works")));
        // Search is opened over the sheet before the answer comes.
        rt.update(|st, _| crate::ui::search::open(st));
        rt.frame(1.0 / 60.0);
        let before = DONE.with(|n| n.get());
        fake.release_writes();
        until_landed(&mut rt, before);
        assert!(matches!(rt.state.top(), Screen::Search(_)), "nothing opens over Search");
        rt.update(|st, _| crate::ui::back(st));
        rt.frame(1.0 / 60.0);
        assert!(shows(&rt, "The channel was made. Open opens it."), "{:?}", texts(&rt));
        // Open reads the channel back by its slug and opens it, posting nothing more.
        fake.serve("/api/works/fiber-cutover/shelf", "{}");
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
        assert_eq!(posts(&fake), 1);
    }

    #[test]
    fn a_channel_found_after_a_retry_with_the_name_edited_keeps_the_name_first_sent() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.fail_reads("/api/works/", Some(0));
        let mut rt = sheet_ready(&fake);
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        // Same slug, other capitals; the read-back finds the channel the first send made.
        fake.fail_reads("/api/works/", None);
        fake.serve("/api/works/fiber-cutover/shelf", "{}");
        type_in(&mut rt, "FIBER CUTOVER", "Again.");
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
        let place = read(&mut rt, |st| match st.top() {
            Screen::Channel(c) => c.place.clone(),
            _ => unreachable!(),
        });
        assert_eq!(place, Place::Channel(Channel::Work("fiber-cutover".into()), "Fiber cutover".into()));
    }

    #[test]
    fn a_sign_in_answer_for_a_closed_sheet_prompts_nothing_and_sends_nothing_again() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet_ready(&fake);
        fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
        fake.hold_writes();
        rt.click("new-channel-open");
        rt.frame(1.0 / 60.0);
        assert!(fake.wait_for_handled("/api/works", std::time::Duration::from_secs(10)));
        // The sheet is closed before the 401 comes.
        rt.update(|st, _| crate::ui::back(st));
        rt.frame(1.0 / 60.0);
        let before = DONE.with(|n| n.get());
        fake.release_writes();
        until_landed(&mut rt, before);
        assert!(read(&mut rt, |st| !st.signin.open), "no sign-in prompt over the screen now on top");
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Home(_))));
        let handled = |f: &Fake| f.handled().iter().filter(|u| u.ends_with("/api/works")).count();
        assert_eq!(handled(&fake), 1, "nothing is sent again");
    }

    #[test]
    fn a_sign_in_answer_for_a_covered_sheet_prompts_nothing_and_leaves_the_sheet_ready() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet_ready(&fake);
        fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
        fake.hold_writes();
        rt.click("new-channel-open");
        rt.frame(1.0 / 60.0);
        assert!(fake.wait_for_handled("/api/works", std::time::Duration::from_secs(10)));
        // Search is opened over the sheet before the 401 comes.
        rt.update(|st, _| crate::ui::search::open(st));
        rt.frame(1.0 / 60.0);
        let before = DONE.with(|n| n.get());
        fake.release_writes();
        until_landed(&mut rt, before);
        assert!(read(&mut rt, |st| !st.signin.open), "no sign-in prompt over the covering screen");
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Search(_))));
        let handled = |f: &Fake| f.handled().iter().filter(|u| u.ends_with("/api/works")).count();
        assert_eq!(handled(&fake), 1, "nothing is sent again");
        // The sheet under it is not left sending, so Open works once it is on top again.
        rt.update(|st, _| crate::ui::back(st));
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if !s.busy)));
    }

    #[test]
    fn two_unanswered_sends_keep_the_name_first_sent_for_the_channel_a_read_back_finds() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        fake.fail_reads("/api/works/fiber-cutover/shelf", Some(404));
        let mut rt = sheet_ready(&fake);
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        // Only the capitals change, so it is the same channel; again no answer, and none found.
        type_in(&mut rt, "FIBER CUTOVER", "Again.");
        click(&mut rt, "new-channel-open");
        on_the_sheet(&mut rt);
        assert!(shows(&rt, "Not sent: Yard did not answer"), "{:?}", texts(&rt));
        // Now the read-back finds it: the channel opens under the first name.
        fake.fail_reads("/api/works/fiber-cutover/shelf", None);
        fake.serve("/api/works/fiber-cutover/shelf", "{}");
        click(&mut rt, "new-channel-open");
        on_a_channel(&mut rt);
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
        rt.click("new-channel-open");
        until(&mut rt, |_| fake.written().iter().any(|(_, u, _)| u.ends_with("/api/works")));
        // Back out of the sheet, and open a second one with a draft.
        rt.click("back");
        rt.frame(1.0 / 60.0);
        rt.update(|st, _| open(st));
        rt.frame(1.0 / 60.0);
        type_in(&mut rt, "Second", "Draft.");
        let depth = read(&mut rt, State::depth);
        let before = DONE.with(|n| n.get());
        fake.release_writes();
        until_landed(&mut rt, before);
        assert_eq!(read(&mut rt, State::depth), depth);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::NewChannel(s) if s.name.text == "Second" && !s.busy)), "the second form keeps its draft");
    }

    /// t-1255: a field's edit hook gives nothing, and does not panic, with no sheet open; it
    /// never picks from a sheet that is not there.
    #[test]
    fn the_field_hook_is_none_with_no_sheet_open() {
        fn never(_: &mut NewChannel) -> &mut TextEdit {
            unreachable!("there is no sheet to pick from")
        }
        let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
        assert!(field_edit(&mut rt.state, never).is_none());
    }
}
