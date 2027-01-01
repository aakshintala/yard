//! The sign-in sheet (app.md, Sign-in). A write that answers 401 `sign_in` opens it; "Sign in"
//! signs in with the passkey, keeps the session's token in the Keychain and sends the refused
//! write once more, by itself, once. "Cancel" closes it and the write shows "Not sent: sign in to
//! Yard first". "Enrol with a code" opens that sheet (`enrol.rs`) over this one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::credentials::Credentials;
use rune::{El, LiveRegion, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit};

use super::State;
use crate::client::auth::{self, Failed};
use crate::client::{Answer, Bytes, Fetch, Method, NoAnswer};

/// Where a session's token is kept in the Keychain: a service of its own for each console's
/// origin, since the Keychain holds one credential per service. Its account is the origin.
const SERVICE: &str = "dev.yard.app.session";

pub(crate) fn service(origin: &str) -> String {
    format!("{SERVICE}:{origin}")
}

/// What a refused write does once the sheet is done: with `true` it is sent once more, with
/// `false` it shows "Not sent: sign in to Yard first".
pub(crate) type Again = Box<dyn FnOnce(&mut State, bool) + Send>;

/// The sheet's state.
#[derive(Default)]
pub(crate) struct SignIn {
    pub(crate) open: bool,
    /// Signing in: the device's prompt is up, or `yardd` is asked.
    pub(crate) busy: bool,
    /// Why the last sign-in did not give a session.
    pub(crate) failed: Option<Failed>,
    /// A passkey was just enrolled from the sheet: it says so until "Sign in" is pressed.
    pub(crate) added: bool,
    /// The writes refused for want of a session, each sent once more after sign-in.
    waiting: Vec<Again>,
    /// Counts the sheets' sign-ins: Cancel ends the one in flight, and its answer, when it
    /// comes, belongs to a sheet that is gone.
    epoch: u64,
    /// Session generation: a read refused with an older one went without the session since given.
    signed: u64,
    /// A kept session was restored at this generation; reads started before it must retry quietly.
    restored: u64,
    /// How many sign-ins have come back, whether their sheet was still there or not.
    #[cfg(test)]
    landed: u32,
    /// The kept session is being read back (`restore`): a read refused meanwhile went without
    /// it, so it opens no sheet.
    restoring: bool,
    /// A read was refused while `restoring`: Home reads again once the session is back.
    reread: bool,
    /// The owner cancelled a sheet a read opened: reads open none again until the app comes back
    /// to the front, so a read on Home's schedule does not ask every 10 s.
    declined: bool,
    /// The session ended and none has been given since: no page left now is kept.
    ended: bool,
}

/// A write answered 401 `sign_in`: the sheet opens, and `again` runs when it closes. With no
/// window to show it on, the write is not sent.
pub(crate) fn refused(st: &mut State, again: Again) {
    end(st);
    if st.handle.is_none() {
        return again(st, false);
    }
    st.signin.waiting.push(again);
    if !st.signin.open {
        st.signin.open = true;
        st.signin.busy = false;
        st.signin.failed = None;
        st.signin.added = false;
    }
}

/// The session has ended: the pages kept from it are dropped, the open ones are emptied, and none
/// is kept until another is given.
fn end(st: &mut State) {
    st.signin.ended = true;
    st.pages.clear();
    for (_, screen) in &mut st.screens {
        if let super::Screen::Channel(c) = screen {
            c.ended();
        }
    }
}

impl SignIn {
    pub(super) fn ended(&self) -> bool {
        self.ended
    }

    pub(super) fn restoring(&self) -> bool {
        self.restoring
    }
}

/// A session is given, as a sign-in that comes back does.
#[cfg(test)]
pub(super) fn given(st: &mut State) {
    st.signin.signed += 1;
    st.signin.ended = false;
    st.signin.open = false;
}

/// Current session generation: captured when a read starts, and advanced by sign-in or restore.
pub(crate) fn signed(st: &State) -> u64 {
    st.signin.signed
}

/// A read answered 401 `sign_in` (console-api.md, "Every read wants a reader"): the sheet opens
/// as it does for a write, and Home reads again once the owner has signed in. Reads on a
/// schedule retry by themselves, so nothing else waits. A read refused while the kept session is
/// still being read back opens none: it went without the token.
pub(crate) fn read_refused(st: &mut State, since: u64) {
    if since != st.signin.signed {
        if since < st.signin.restored {
            retry_after_restore(st);
        }
        return;
    }
    if st.signin.restoring {
        st.signin.reread = true;
        return;
    }
    end(st);
    if st.signin.declined || st.signin.open {
        return;
    }
    refused(
        st,
        Box::new(|st, signed| {
            if signed {
                super::home::refresh(st);
            } else {
                st.signin.declined = true;
            }
        }),
    );
}

fn retry_after_restore(st: &mut State) {
    match st.top() {
        super::Screen::Home(_) => super::home::refresh(st),
        super::Screen::Thread(thread) => super::thread::refresh(st, thread.id),
        _ => {}
    }
}

/// Reads refused from now on open no sheet, as after a Cancel (the screens' tests).
#[cfg(test)]
pub(crate) fn decline(st: &mut State) {
    st.signin.declined = true;
}

/// The app came back to the front: a read refused from now on may open the sheet again.
pub(crate) fn forward(st: &mut State) {
    st.signin.declined = false;
}

/// The reads one piece of work makes, watched for a 401 `sign_in`. Everything else goes to the
/// client it wraps unchanged.
pub(super) struct Watch<'a> {
    fetch: &'a dyn Fetch,
    refused: AtomicBool,
}

impl<'a> Watch<'a> {
    pub(super) fn new(fetch: &'a dyn Fetch) -> Watch<'a> {
        Watch {
            fetch,
            refused: AtomicBool::new(false),
        }
    }

    /// Whether a plain read was answered 401 `sign_in`.
    pub(super) fn refused(&self) -> bool {
        self.refused.load(Ordering::Relaxed)
    }
}

/// Whether `answer` is a 401 `sign_in`: no credential, or an expired session. A 403 `forbidden`
/// is not, and asks for no sign-in.
fn signs_in(answer: &Result<Answer, NoAnswer>) -> bool {
    answer.as_ref().is_ok_and(crate::client::is_sign_in)
}

impl Fetch for Watch<'_> {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        let answer = self.fetch.get(url);
        if signs_in(&answer) {
            self.refused.store(true, Ordering::Relaxed);
        }
        answer
    }

    /// A slow read keeps its longer limit, and is watched as a plain read is.
    fn get_slow(&self, url: &str) -> Result<Answer, NoAnswer> {
        let answer = self.fetch.get_slow(url);
        if signs_in(&answer) {
            self.refused.store(true, Ordering::Relaxed);
        }
        answer
    }

    /// The session reads are watched as every read is: their 401 opens the sheet.
    fn get_session(&self, url: &str) -> Result<Answer, NoAnswer> {
        let answer = self.fetch.get_session(url);
        if signs_in(&answer) {
            self.refused.store(true, Ordering::Relaxed);
        }
        answer
    }

    fn get_bytes(&self, url: &str) -> Result<Bytes, NoAnswer> {
        self.fetch.get_bytes(url)
    }

    fn send(&self, method: Method, url: &str, body: &[u8]) -> Result<Answer, NoAnswer> {
        self.fetch.send(method, url, body)
    }

    fn send_with(
        &self,
        method: Method,
        url: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> Result<Answer, NoAnswer> {
        self.fetch.send_with(method, url, body, headers)
    }

    fn set_token(&self, origin: &str, token: Option<String>) {
        self.fetch.set_token(origin, token)
    }

    fn upload(
        &self,
        url: &str,
        name: &str,
        body: &[u8],
        sent: &(dyn Fn(u64) + Sync),
    ) -> Result<Answer, NoAnswer> {
        self.fetch.upload(url, name, body, sent)
    }

    fn send_signed(&self, url: &str, body: &[u8], challenge: &str) -> Result<Answer, NoAnswer> {
        self.fetch.send_signed(url, body, challenge)
    }
}

/// Opens the sheet with no write waiting on it: the moved-console notice's "Use new address"
/// goes to sign-in (`moved`). With no window to show it on, nothing opens.
pub(crate) fn open(st: &mut State) {
    if st.handle.is_none() || st.signin.open {
        return;
    }
    st.signin.open = true;
    st.signin.busy = false;
    st.signin.failed = None;
    st.signin.added = false;
}

/// A passkey was enrolled from this sheet: it says so and offers "Sign in" again. Enrolling did
/// not sign in, so no device prompt comes until the owner presses it (app.md, Sign-in).
pub(crate) fn added(st: &mut State) {
    st.signin.failed = None;
    st.signin.added = true;
}

/// Reads the token kept for the kept origin and gives it to the client for that origin alone.
/// Another console's token is never sent to this one, and a token read late for an origin the
/// owner has left is still its own. Then it reads the notification permission (`notify::start`).
pub(crate) fn restore(st: &mut State) {
    let Some(origin) = st.kept() else {
        super::home::refresh(st);
        super::notify::start(st);
        return;
    };
    let keychain = st.keychain.clone();
    // Another address, or the same one at launch: a sheet cancelled before asks nothing of it.
    st.signin.declined = false;
    st.signin.ended = false;
    st.signin.restoring = true;
    let started = super::run(
        st,
        move |fetch| {
            let kept = keychain.read(&service(&origin)).ok().flatten();
            let token = kept.and_then(|c| String::from_utf8(c.secret().to_vec()).ok());
            let restored = token.is_some();
            if restored {
                fetch.set_token(&origin, token);
            }
            restored
        },
        // Notifications send to the console only once the session is back: before it, the push
        // address would go without it and be refused. So does how the last launch ended.
        |st, restored, _| {
            st.signin.restoring = false;
            if restored {
                st.signin.signed += 1;
                st.signin.ended = false;
                st.signin.restored = st.signin.signed;
            }
            // Home's launch reads need the kept token; never start them alongside restore.
            st.signin.reread = false;
            retry_after_restore(st);
            super::notify::start(st);
            send_ended(st);
            super::daily_speed::send(st);
        },
    );
    if !started {
        st.signin.restoring = false;
    }
}

/// Sends the reports of how earlier launches ended, if any wait (app.md, "How the app last
/// ended").
pub(super) fn send_ended(st: &mut State) {
    let (Some(origin), Some(dir)) = (st.kept(), st.ended.clone()) else {
        return;
    };
    super::run(
        st,
        move |fetch| crate::ended::send(fetch, &origin, &dir),
        |_, _, _| {},
    );
}

/// Keeps `token` in the Keychain for `origin`. A Keychain that refuses is a sign-in that did
/// not work: the owner would be signed in until the app closes, and asked again after.
fn keep(keychain: &Credentials, origin: &str, token: &str) -> Result<(), Failed> {
    keychain
        .write(&service(origin), origin, token.as_bytes())
        .map_err(|e| {
            Failed::Refused(format!(
                "the session could not be kept in the Keychain ({e})"
            ))
        })
}

/// Signs in at `origin`, keeps the token and gives it to `fetch`, in that order: the client never
/// holds a token the Keychain does not. With no keychain (a `--data-dir` copy) the token lives
/// only until the app closes, and no credential is written.
fn session(
    fetch: &dyn crate::client::Fetch,
    passkey: &dyn crate::platform::Passkey,
    keychain: Option<&Credentials>,
    origin: &str,
) -> Result<(), Failed> {
    let token = auth::sign_in(fetch, passkey, origin)?;
    if let Some(keychain) = keychain {
        keep(keychain, origin, &token)?;
    }
    fetch.set_token(origin, Some(token));
    Ok(())
}

fn sign_in(st: &mut State, tx: &mut Tx) {
    if st.signin.busy || st.signin.failed == Some(Failed::NoPasskey) {
        return;
    }
    let Some(origin) = st.kept() else {
        return;
    };
    st.signin.busy = true;
    st.signin.failed = None;
    st.signin.added = false;
    let epoch = st.signin.epoch;
    let passkey = Arc::clone(&st.passkey);
    let keychain = st.keep_session.then(|| st.keychain.clone());
    let work = move |fetch: &dyn crate::client::Fetch| {
        session(fetch, &*passkey, keychain.as_ref(), &origin)
    };
    if !super::run(st, work, move |st, answer, tx| {
        landed(st, epoch, answer, tx)
    }) {
        landed(st, epoch, Err(Failed::Unreachable), tx);
    }
}

/// A sign-in came back. One that belongs to a sheet the owner has since cancelled changes
/// nothing: its sheet is gone, and the one open now (if any) is not the one it was pressed on.
fn landed(st: &mut State, epoch: u64, answer: Result<(), Failed>, tx: &mut Tx) {
    #[cfg(test)]
    {
        st.signin.landed += 1;
    }
    if answer.is_ok() {
        st.signin.signed += 1;
        st.signin.ended = false;
    }
    if epoch != st.signin.epoch {
        return;
    }
    st.signin.busy = false;
    match answer {
        Ok(()) => {
            st.signin.open = false;
            st.signin.failed = None;
            // A launch whose session had lapsed sends how the last one ended once it is back.
            send_ended(st);
            super::daily_speed::send(st);
            for again in std::mem::take(&mut st.signin.waiting) {
                again(st, true);
            }
        }
        Err(failed) => {
            if st.signin.open {
                tx.announce(failed.line(), LiveRegion::Assertive);
            }
            st.signin.failed = Some(failed);
        }
    }
}

fn cancel(st: &mut State) {
    st.signin.epoch += 1;
    st.signin.busy = false;
    st.signin.open = false;
    st.signin.failed = None;
    st.signin.added = false;
    for again in std::mem::take(&mut st.signin.waiting) {
        again(st, false);
    }
}

/// The sheet, over whatever is drawn.
pub(crate) fn sheet(st: &State, k: &Kit, width: f32, layer: &mut Vec<El>) {
    let s = &st.signin;
    let mut body = col().gap(12.0).px(16.0).pb(16.0).child(
        text("Use your passkey to continue.")
            .font(k.ty.ui)
            .color(k.c.text_base)
            .wrap()
            .key("signin-ask"),
    );
    let line = match (&s.failed, s.added) {
        (Some(failed), _) => Some(failed.line()),
        (None, true) => Some("Passkey added. Sign in with it.".to_owned()),
        (None, false) => None,
    };
    if let Some(line) = line {
        body = body.child(
            text(line)
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .live_region(LiveRegion::Assertive)
                .key("signin-line"),
        );
    }
    let mut buttons = row().gap(8.0);
    if s.failed != Some(Failed::NoPasskey) {
        buttons = buttons.child(
            Button::new("Sign in")
                .variant(ButtonVariant::Contrast)
                .disabled(s.busy)
                .on_press(sign_in)
                .build(k)
                .key("signin-go"),
        );
    }
    buttons = buttons.child(
        Button::new("Cancel")
            .on_press(cancel)
            .build(k)
            .key("signin-cancel"),
    );
    // Offered always: a device cannot know whether another device's passkey syncs to it.
    let enrol = Button::new("Enrol with a code")
        .disabled(s.busy)
        .on_press(super::enrol::from_sign_in)
        .build(k)
        .key("signin-enrol");
    Dialog::new("signin", "Sign in to Yard")
        // Hidden, not closed, while the enrol sheet it opened is up: that sheet returns to it.
        .open(s.open && !(st.enrol.open && st.enrol.from == super::enrol::From::SignIn))
        .width(width.min(400.0) - 32.0)
        .fit()
        .close_button(false)
        .click_outside(false)
        .child(body.child(buttons).child(enrol))
        .on_close(cancel)
        .build(k, layer);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::credentials::Credentials;
    use rune::{Key, Runtime};

    use super::*;
    use crate::fixtures::{Fake, Passkeys};
    use crate::ui::{Screen, thread};
    use crate::ui_tests::{
        KEPT, PHONE, has, home_settled, kept, press, read, runtime, texts, until,
    };

    const OPTIONS: &str = r#"{"publicKey":{"challenge":"c-login","rpId":"yard.example.ts.net"}}"#;
    const NOT_SENT: &str = "Not sent: sign in to Yard first";

    /// A console with a passkey, whose session is the token sign-in gives, and the app on a
    /// thread whose reply box holds `hello`.
    fn console() -> Arc<Fake> {
        let fake = Arc::new(Fake::console());
        fake.answer_auth("/auth/login/options", 200, OPTIONS);
        fake.answer_auth(
            "/auth/login",
            200,
            r#"{"ok":true,"text":"Signed in with phone","token":"tok-1","expires_at":1}"#,
        );
        fake.require_session("tok-1");
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent"}"#);
        fake
    }

    fn app(fake: &Arc<Fake>, passkey: &Arc<Passkeys>) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
        let passkey = Arc::clone(passkey);
        rt.update(move |st, _| {
            st.passkey = passkey;
            forward(st);
        });
        rt
    }

    /// Opens thread 10, types `hello` and presses Send.
    fn send(rt: &mut Runtime<State>) {
        rt.update(|st, _| super::super::home::refresh(st));
        until(rt, home_settled);
        rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Opened".into()));
        until(rt, |st| matches!(st.top(), Screen::Thread(t) if t.idle()));
        rt.update(|st, _| {
            if let Screen::Thread(t) = st.top_mut() {
                t.draft = rune::TextEdit::new("hello");
            }
        });
        rt.update(|st, _| thread::send(st, 10));
    }

    fn replies(fake: &Fake) -> usize {
        fake.written()
            .iter()
            .filter(|w| w.1.ends_with("/api/topics/10/reply"))
            .count()
    }

    fn draft(rt: &mut Runtime<State>) -> String {
        read(rt, |st| match st.top() {
            Screen::Thread(t) => t.draft.text.clone(),
            _ => String::new(),
        })
    }

    fn error(rt: &mut Runtime<State>) -> Option<String> {
        read(rt, |st| match st.top() {
            Screen::Thread(t) => t.error().map(str::to_owned),
            _ => None,
        })
    }

    fn open(st: &State) -> bool {
        st.signin.open
    }

    #[test]
    fn a_refused_parallel_home_read_opens_sign_in() {
        struct RefusePart {
            fake: Arc<Fake>,
            path: &'static str,
        }
        impl Fetch for RefusePart {
            fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
                if url.ends_with(self.path) {
                    Ok(Answer {
                        status: 401,
                        body: r#"{"error":"sign_in"}"#.into(),
                    })
                } else {
                    self.fake.get(url)
                }
            }
        }
        for path in ["/api/needs-you", "/api/inbox"] {
            let fake = Arc::new(Fake::console());
            let mut rt = runtime(&fake, kept(KEPT), PHONE);
            let fetch = Arc::new(RefusePart { fake, path });
            rt.update(move |st, _| {
                st.fetch = fetch;
                forward(st);
                super::super::home::refresh(st);
            });
            until(&mut rt, open);
        }
    }

    #[test]
    fn a_refused_write_opens_the_sheet() {
        let fake = console();
        let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
        send(&mut rt);
        until(&mut rt, open);
        let shown = texts(&rt);
        for line in [
            "Sign in to Yard",
            "Use your passkey to continue.",
            "Sign in",
            "Cancel",
        ] {
            assert!(shown.contains(&line.to_owned()), "{line} in {shown:?}");
        }
        assert!(!shown.contains(&NOT_SENT.to_owned()));
    }

    #[test]
    fn sign_in_keeps_the_token_and_sends_the_write_once_more() {
        let fake = console();
        let passkey = Arc::new(Passkeys::signing());
        let mut rt = app(&fake, &passkey);
        send(&mut rt);
        until(&mut rt, open);
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |st| !open(st) && draft_empty(st));
        assert_eq!(passkey.asked(), ["c-login"]);
        assert_eq!(fake.token(KEPT).as_deref(), Some("tok-1"));
        // The refused reply, then the one sent by itself, which carried the token.
        assert_eq!(replies(&fake), 2);
        let last = fake.heads().last().cloned().unwrap();
        assert!(last.contains(&("Authorization".into(), "Bearer tok-1".into())));
        let kept = read(&mut rt, |st| {
            st.keychain.read(&service(KEPT)).unwrap().unwrap()
        });
        assert_eq!((kept.account(), kept.secret()), (KEPT, &b"tok-1"[..]));
        assert_eq!(error(&mut rt), None);
    }

    /// A `--data-dir` copy signs in for this run alone: the token reaches the client and no
    /// credential is written.
    #[test]
    fn a_data_dir_copy_signs_in_without_writing_a_credential() {
        let fake = console();
        let passkey = Arc::new(Passkeys::signing());
        // Started as `main` starts it: the flag alone turns the credential off.
        let dir = std::env::temp_dir().join(format!("yard-app-signin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        rune::prefs::Prefs::at(dir.join("prefs.json"))
            .set("origin", KEPT)
            .unwrap();
        let device = crate::ui_tests::device_for(PHONE);
        let arg = dir.to_str().unwrap();
        let mut rt = crate::ui_tests::runtime_args(&fake, &["--data-dir", arg], device, PHONE);
        let passkey = Arc::clone(&passkey);
        rt.update(move |st, _| st.passkey = passkey);
        send(&mut rt);
        until(&mut rt, open);
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |st| !open(st) && draft_empty(st));
        assert_eq!(fake.token(KEPT).as_deref(), Some("tok-1"));
        let kept = read(&mut rt, |st| st.keychain.read(&service(KEPT)).unwrap());
        assert!(kept.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Home settled on its lists.
    fn home_ready(st: &State) -> bool {
        matches!(st.top(), Screen::Home(h) if matches!(h.read, crate::ui::home::Read::Ready(_)))
    }

    #[test]
    fn a_read_refused_for_want_of_a_reader_opens_the_sheet_and_home_reads_after_sign_in() {
        let fake = console();
        fake.require_reader();
        let passkey = Arc::new(Passkeys::signing());
        let mut rt = app(&fake, &passkey);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, open);
        assert!(texts(&rt).contains(&"Sign in to Yard".to_owned()));
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |st| !open(st) && home_ready(st));
        assert_eq!(fake.token(KEPT).as_deref(), Some("tok-1"));
    }

    #[test]
    fn a_read_cancelled_asks_again_only_once_the_app_is_back_in_front() {
        let fake = console();
        fake.require_reader();
        let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, open);
        crate::ui_tests::tap(&mut rt, "signin-cancel");
        until(&mut rt, |st| !open(st));
        let landed = read(&mut rt, |st| st.landed);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, |st| st.landed > landed);
        assert!(!read(&mut rt, open));
        rt.update(|st, _| forward(st));
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, open);
    }

    #[test]
    fn a_read_refused_for_its_scope_opens_no_sheet() {
        let fake = Arc::new(Fake::answering(
            403,
            r#"{"ok":false,"error":"forbidden","detail":"no"}"#,
        ));
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| forward(st));
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, |st| st.landed > 0);
        assert!(!read(&mut rt, open));
    }

    #[test]
    fn a_session_read_refused_for_want_of_a_reader_is_watched_like_any_read() {
        let fake = console();
        fake.require_reader();
        let watch = Watch::new(&*fake);
        let _ = watch.get_session(&format!("{KEPT}/api/tickets/38/sessions"));
        assert!(watch.refused());
    }

    #[test]
    fn a_slow_read_goes_to_the_clients_slow_read_and_is_watched() {
        struct Slow;
        impl Fetch for Slow {
            fn get(&self, _: &str) -> Result<Answer, NoAnswer> {
                Err(NoAnswer)
            }
            fn get_slow(&self, _: &str) -> Result<Answer, NoAnswer> {
                Ok(Answer {
                    status: 401,
                    body: r#"{"ok":false,"error":"sign_in"}"#.into(),
                })
            }
        }
        let watch = Watch::new(&Slow);
        let answer = watch.get_slow("http://yard.test/api/system").unwrap();
        assert_eq!(answer.status, 401);
        assert!(watch.refused());
    }

    #[test]
    fn a_tokenless_read_refused_after_restore_opens_no_sheet() {
        use rune::prefs::Prefs;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::{Condvar, Mutex};

        struct Slow {
            fake: Arc<Fake>,
            started: AtomicBool,
            returned: AtomicBool,
            tokened: AtomicUsize,
            release: (Mutex<bool>, Condvar),
        }
        impl Fetch for Slow {
            fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
                if self.fake.token(KEPT).is_none() && !self.started.swap(true, Ordering::SeqCst) {
                    let (lock, wake) = &self.release;
                    let released = lock.lock().unwrap();
                    let _ = wake
                        .wait_timeout_while(released, std::time::Duration::from_secs(10), |r| !*r)
                        .unwrap();
                    self.returned.store(true, Ordering::SeqCst);
                    return Ok(Answer {
                        status: 401,
                        body: r#"{"ok":false,"error":"sign_in"}"#.into(),
                    });
                }
                if self.fake.token(KEPT).is_some() {
                    self.tokened.fetch_add(1, Ordering::SeqCst);
                }
                self.fake.get(url)
            }
            fn set_token(&self, origin: &str, token: Option<String>) {
                self.fake.set_token(origin, token);
            }
        }
        let fake = console();
        fake.require_reader();
        let slow = Arc::new(Slow {
            fake: Arc::clone(&fake),
            started: AtomicBool::new(false),
            returned: AtomicBool::new(false),
            tokened: AtomicUsize::new(0),
            release: (Mutex::new(false), Condvar::new()),
        });
        let fetch = Arc::clone(&slow);
        let handled = Arc::new(AtomicBool::new(false));
        let handled_in_update = Arc::clone(&handled);
        let mut rt = runtime(&fake, Prefs::memory(), PHONE);
        rt.update(move |st, _| {
            st.prefs.set("origin", KEPT).unwrap();
            keep(&st.keychain, KEPT, "tok-1").unwrap();
            st.fetch = fetch;
            super::super::reset(
                st,
                super::super::Screen::Home(super::super::home::Home::loading(KEPT.into())),
            );
            forward(st);
            super::super::run(
                st,
                move |fetch| fetch.get(&format!("{KEPT}/api/nav")),
                move |_, _, _| handled_in_update.store(true, Ordering::SeqCst),
            );
        });
        until(&mut rt, |_| slow.started.load(Ordering::SeqCst));
        rt.update(|st, _| restore(st));
        until(&mut rt, |st| {
            !st.signin.restoring && fake.token(KEPT).is_some()
        });
        until(&mut rt, |_| slow.tokened.load(Ordering::SeqCst) > 0);
        let tokened_before_release = slow.tokened.load(Ordering::SeqCst);
        *slow.release.0.lock().unwrap() = true;
        slow.release.1.notify_all();
        until(&mut rt, |_| {
            slow.returned.load(Ordering::SeqCst)
                && handled.load(Ordering::SeqCst)
                && slow.tokened.load(Ordering::SeqCst) > tokened_before_release
        });
        assert!(
            !read(&mut rt, open),
            "a tokenless read opened sign-in after restore"
        );
        assert!(
            read(&mut rt, home_ready),
            "Home did not read again with the kept token"
        );
    }

    #[test]
    fn a_notification_launch_read_refused_after_restore_retries_the_thread_without_a_sheet() {
        use rune::prefs::Prefs;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Condvar, Mutex};

        struct Slow {
            fake: Arc<Fake>,
            started: AtomicBool,
            returned: AtomicBool,
            release: (Mutex<bool>, Condvar),
        }
        impl Fetch for Slow {
            fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
                if self.fake.token(KEPT).is_none() {
                    self.started.store(true, Ordering::SeqCst);
                    let (lock, wake) = &self.release;
                    let released = lock.lock().unwrap();
                    let _ = wake
                        .wait_timeout_while(released, std::time::Duration::from_secs(3), |r| !*r)
                        .unwrap();
                    self.returned.store(true, Ordering::SeqCst);
                    return Ok(Answer {
                        status: 401,
                        body: r#"{"ok":false,"error":"sign_in"}"#.into(),
                    });
                }
                self.fake.get(url)
            }
            fn set_token(&self, origin: &str, token: Option<String>) {
                self.fake.set_token(origin, token);
            }
        }

        let fake = console();
        fake.require_reader();
        let slow = Arc::new(Slow {
            fake: Arc::clone(&fake),
            started: AtomicBool::new(false),
            returned: AtomicBool::new(false),
            release: (Mutex::new(false), Condvar::new()),
        });
        let fetch = Arc::clone(&slow);
        let mut rt = runtime(&fake, Prefs::memory(), PHONE);
        rt.update(move |st, _| {
            st.prefs.set("origin", KEPT).unwrap();
            keep(&st.keychain, KEPT, "tok-1").unwrap();
            st.fetch = fetch;
            forward(st);
            let press = crate::platform::notify::Press {
                thread: Some(10),
                question: None,
                confirm: None,
                device: None,
            };
            super::super::notify::pressed(st, press);
        });
        until(&mut rt, |_| slow.started.load(Ordering::SeqCst));
        rt.update(|st, _| restore(st));
        until(&mut rt, |st| {
            !st.signin.restoring && fake.token(KEPT).is_some()
        });
        let release_start = read(&mut rt, |st| st.ran);
        *slow.release.0.lock().unwrap() = true;
        slow.release.1.notify_all();
        until(&mut rt, |st| {
            slow.returned.load(Ordering::SeqCst)
                && st.ran > release_start
                && matches!(st.top(), Screen::Thread(t) if !t.reading && matches!(t.read, super::super::thread::Read::Ready(_)))
        });
        assert!(!read(&mut rt, open), "the notification tap opened sign-in");
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 10)
        ));
    }

    #[test]
    fn a_read_refused_before_the_owner_signed_in_opens_no_second_sheet() {
        let fake = console();
        let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
        // The read started with no session; a sign-in has since given one.
        let since = read(&mut rt, |st| st.signin.signed);
        rt.update(|st, _| st.signin.signed += 1);
        rt.update(move |st, _| read_refused(st, since));
        assert!(!read(&mut rt, open));
        rt.update(|st, _| {
            let now = st.signin.signed;
            read_refused(st, now)
        });
        assert!(read(&mut rt, open));
    }

    fn draft_empty(st: &State) -> bool {
        matches!(st.top(), Screen::Thread(t) if t.draft.text.is_empty())
    }

    const OTHER: &str = "https://other.example";

    #[test]
    fn the_kept_token_is_sent_after_a_restart_to_its_own_console_alone() {
        let fake = console();
        let passkey = Arc::new(Passkeys::signing());
        let mut rt = app(&fake, &passkey);
        let keychain = read(&mut rt, |st| st.keychain.clone());
        keep(&keychain, KEPT, "tok-1").unwrap();
        keep(&keychain, OTHER, "tok-9").unwrap();
        rt.update(|st, _| restore(st));
        until(&mut rt, |_| fake.token(KEPT).is_some());
        assert_eq!(fake.token(KEPT).as_deref(), Some("tok-1"));
        // The token kept for another console is not given for this one.
        assert_eq!(fake.token(OTHER), None);
    }

    /// Waits until the one report in `dir` is written to the kept console and deleted, and checks
    /// what was sent. The file `report` is renamed before the send, so its absence alone does not
    /// show that the report went.
    fn report_taken(rt: &mut Runtime<State>, fake: &Fake, dir: &std::path::Path) {
        let sent = || -> Vec<_> {
            fake.written()
                .into_iter()
                .filter(|(_, url, _)| url == &format!("{KEPT}/api/app-reports"))
                .collect()
        };
        until(rt, |_| {
            !sent().is_empty() && std::fs::read_dir(dir).unwrap().next().is_none()
        });
        let sent = sent();
        assert_eq!(sent.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&sent[0].2).unwrap();
        assert_eq!(body["text"], "The app panicked.");
        assert!(!body["id"].as_str().unwrap().is_empty());
    }

    /// How the last launch ended goes to `yardd` once the session is back, with that session,
    /// and is deleted once taken (app.md, "How the app last ended").
    #[test]
    fn how_the_last_launch_ended_is_sent_once_the_session_is_back() {
        let fake = console();
        let passkey = Arc::new(Passkeys::signing());
        let mut rt = app(&fake, &passkey);
        let dir = std::env::temp_dir().join(format!("yard-ended-signin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("report"), "The app panicked.").unwrap();
        let kept_dir = dir.clone();
        rt.update(move |st, _| st.ended = Some(kept_dir));
        let keychain = read(&mut rt, |st| st.keychain.clone());
        keep(&keychain, KEPT, "tok-1").unwrap();
        rt.update(|st, _| restore(st));
        report_taken(&mut rt, &fake, &dir);
    }

    /// A launch with no usable token sends the report once the owner signs in.
    #[test]
    fn the_report_is_sent_when_a_later_sign_in_lands() {
        let fake = console();
        let passkey = Arc::new(Passkeys::signing());
        let mut rt = app(&fake, &passkey);
        let dir = std::env::temp_dir().join(format!("yard-ended-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("report"), "The app panicked.").unwrap();
        let kept_dir = dir.clone();
        rt.update(move |st, _| st.ended = Some(kept_dir));
        rt.update(sign_in);
        report_taken(&mut rt, &fake, &dir);
    }

    #[test]
    fn each_console_keeps_its_own_token() {
        let keychain = Credentials::memory();
        keep(&keychain, KEPT, "tok-1").unwrap();
        keep(&keychain, OTHER, "tok-9").unwrap();
        // Signing in to the second did not replace the first's.
        for (origin, token) in [(KEPT, "tok-1"), (OTHER, "tok-9")] {
            let kept = keychain.read(&service(origin)).unwrap().unwrap();
            assert_eq!((kept.account(), kept.secret()), (origin, token.as_bytes()));
        }
    }

    #[test]
    fn a_session_the_keychain_refuses_is_a_sign_in_that_failed() {
        let fake = console();
        // An origin with a NUL cannot be an account: the Keychain refuses it.
        let origin = "https://yard.example.ts.net\0";
        let failed = session(
            &*fake,
            &Passkeys::signing(),
            Some(&Credentials::memory()),
            origin,
        );
        let Err(Failed::Refused(why)) = failed else {
            panic!("{failed:?}");
        };
        assert!(why.contains("could not be kept in the Keychain"), "{why}");
        assert_eq!(
            fake.token(origin),
            None,
            "no token the Keychain does not hold"
        );
        assert!(
            Failed::Refused(why)
                .line()
                .starts_with("Sign-in did not work: ")
        );
    }

    #[test]
    fn a_second_refusal_after_sign_in_sends_nothing_more() {
        let fake = console();
        // The console takes the sign-in but not the token it gave.
        fake.require_session("another");
        let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
        send(&mut rt);
        until(&mut rt, open);
        crate::ui_tests::tap(&mut rt, "signin-go");
        // The line is set as the second answer lands, and the thread is then sending nothing: a
        // third write would have started in that same step.
        until(&mut rt, |st| {
            !open(st)
                && error_is(st, NOT_SENT)
                && matches!(st.top(), Screen::Thread(t) if !t.sending)
        });
        assert_eq!(replies(&fake), 2, "sent once more, once");
        assert!(!read(&mut rt, open), "the sheet does not open again");
        assert_eq!(draft(&mut rt), "hello");
    }

    fn error_is(st: &State, line: &str) -> bool {
        matches!(st.top(), Screen::Thread(t) if t.error() == Some(line))
    }

    #[test]
    fn cancel_keeps_the_draft_and_says_not_sent() {
        let fake = console();
        let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
        send(&mut rt);
        until(&mut rt, open);
        assert_eq!(
            error(&mut rt),
            None,
            "the line shows only once the sheet is done"
        );
        crate::ui_tests::tap(&mut rt, "signin-cancel");
        rt.frame(1.0 / 60.0);
        assert!(!read(&mut rt, open));
        assert_eq!(error(&mut rt).as_deref(), Some(NOT_SENT));
        assert_eq!(draft(&mut rt), "hello");
        assert_eq!(replies(&fake), 1);
    }

    #[test]
    fn a_sign_in_that_lands_after_cancel_does_not_touch_the_next_sheet() {
        let fake = console();
        let (passkey, answer) = Passkeys::held();
        let passkey = Arc::new(passkey);
        let mut rt = app(&fake, &passkey);
        send(&mut rt);
        until(&mut rt, open);
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |_| !passkey.asked().is_empty());
        // The prompt is still up when the owner cancels, and another write is refused.
        crate::ui_tests::tap(&mut rt, "signin-cancel");
        rt.frame(1.0 / 60.0);
        assert_eq!(error(&mut rt).as_deref(), Some(NOT_SENT));
        rt.update(|st, _| thread::send(st, 10));
        until(&mut rt, open);
        assert_eq!(replies(&fake), 2);
        // The first sign-in now ends. It belongs to the sheet that was cancelled.
        answer.send(()).unwrap();
        until(&mut rt, |st| st.signin.landed == 1);
        assert!(read(&mut rt, open), "the new sheet is not closed by it");
        assert!(read(&mut rt, |st| !st.signin.busy));
        assert_eq!(replies(&fake), 2, "nothing is sent for it");
        assert_eq!(draft(&mut rt), "hello");
        assert_eq!(error(&mut rt), None);
    }

    #[test]
    fn a_401_that_is_not_sign_in_is_a_refusal_and_opens_no_sheet() {
        for code in ["assertion_required", "challenge_required"] {
            let fake = Arc::new(Fake::console());
            fake.answer_writes(
                401,
                &format!(r#"{{"ok":false,"error":"{code}","detail":"this needs your passkey"}}"#),
            );
            let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
            send(&mut rt);
            until(&mut rt, |st| {
                error_is(st, "Not sent: this needs your passkey")
            });
            assert!(!read(&mut rt, open), "{code}");
            assert_eq!(replies(&fake), 1, "{code}: not sent again");
            assert_eq!(draft(&mut rt), "hello");
        }
    }

    /// Presses "Sign in" and waits for the sheet's line.
    fn failed_with(fake: &Arc<Fake>, passkey: Passkeys) -> (Runtime<State>, String) {
        let mut rt = app(fake, &Arc::new(passkey));
        send(&mut rt);
        until(&mut rt, open);
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |st| st.signin.failed.is_some());
        let line = read(&mut rt, |st| st.signin.failed.as_ref().unwrap().line());
        assert!(read(&mut rt, open), "the sheet stays");
        assert!(texts(&rt).contains(&line), "{line} is shown");
        assert_eq!(error(&mut rt), None);
        assert_eq!(replies(fake), 1, "nothing is sent again");
        (rt, line)
    }

    #[test]
    fn a_cancelled_prompt_leaves_the_sheet_with_its_line() {
        let fake = console();
        let (mut rt, line) = failed_with(&fake, Passkeys::cancelling());
        assert_eq!(line, "Sign-in was cancelled.");
        assert!(has(&rt, "signin-go"), "Sign in can be pressed again");
        // Pressed again with the device now signing, the write goes.
        rt.update(|st, _| {
            st.passkey = Arc::new(Passkeys::signing());
        });
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |st| !open(st) && draft_empty(st));
        assert_eq!(replies(&fake), 2);
    }

    #[test]
    fn with_no_passkey_registered_sign_in_is_not_offered() {
        let fake = console();
        fake.answer_auth(
            "/auth/login/options",
            409,
            r#"{"ok":false,"error":"no passkey"}"#,
        );
        let (rt, line) = failed_with(&fake, Passkeys::signing());
        assert_eq!(line, "No passkey is registered for Yard yet.");
        assert!(!has(&rt, "signin-go"));
        assert!(has(&rt, "signin-cancel"));
    }

    #[test]
    fn a_busy_console_says_try_again() {
        let fake = console();
        fake.answer_auth("/auth/login/options", 503, "{}");
        let (rt, line) = failed_with(&fake, Passkeys::signing());
        assert_eq!(
            line,
            "Yard cannot sign you in right now. Try again in a moment."
        );
        assert!(has(&rt, "signin-go"));
    }

    #[test]
    fn an_unreachable_console_names_the_tailnet() {
        let fake = console();
        let mut rt = app(&fake, &Arc::new(Passkeys::signing()));
        send(&mut rt);
        until(&mut rt, open);
        fake.fall_silent();
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |st| st.signin.failed.is_some());
        assert!(
            texts(&rt).contains(
                &"Cannot reach Yard. Check that this device is on the tailnet.".to_owned()
            )
        );
    }

    /// Finds the node of the accessibility tree named `name` with `role`.
    fn node(
        tree: &rune::rune_json::Value,
        name: &str,
        role: &str,
    ) -> Option<rune::rune_json::Value> {
        if tree["name"] == name && tree["role"] == role {
            return Some(tree.clone());
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|c| node(c, name, role))
    }

    #[test]
    fn a_failure_line_is_announced() {
        let fake = console();
        let (rt, line) = failed_with(&fake, Passkeys::cancelling());
        let tree = rt.accessibility_json();
        let live = |n: Option<rune::rune_json::Value>| {
            n.is_some_and(|n| n["states"].to_string().contains("live-assertive"))
        };
        assert!(
            live(node(&tree, &line, "label")),
            "the line is a live region: {tree}"
        );
        assert!(
            live(node(&tree, &line, "status")),
            "the line is announced: {tree}"
        );
    }

    #[test]
    fn the_buttons_are_reached_by_the_keyboard() {
        let fake = console();
        let mut rt = app(&fake, &Arc::new(Passkeys::cancelling()));
        send(&mut rt);
        until(&mut rt, open);
        let focused = |rt: &Runtime<State>| {
            crate::ui_tests::on_screen(rt)
                .into_iter()
                .find(|e| e.focused)
                .and_then(|e| e.key)
        };
        let mut reached = Vec::new();
        for _ in 0..4 {
            press(&mut rt, Key::Tab);
            reached.extend(focused(&rt));
        }
        assert!(reached.iter().any(|k| k == "signin-go"), "{reached:?}");
        assert!(reached.iter().any(|k| k == "signin-cancel"), "{reached:?}");
        // Space on the focused "Sign in" signs in.
        while focused(&rt).as_deref() != Some("signin-go") {
            press(&mut rt, Key::Tab);
        }
        press(&mut rt, Key::Text(" ".into()));
        until(&mut rt, |st| st.signin.failed.is_some());
    }
}
