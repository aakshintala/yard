//! "Allow once" and "Deny" on a permission card's notification (app.md, Encrypted
//! notifications; D-1124-1, D-1124-2). A press goes to the console the notification came from,
//! when that one is still remembered: it reads the card's thread for its request, writes the
//! answer as the card does, and on a failed write posts one notification with a fixed line. The
//! card in the app is not touched: it shows its real state when the owner opens it.

use rune::credentials::Credentials;

use super::State;
use crate::client::thread::Thread;
use crate::client::{Fetch, Method, NoAnswer};
use crate::platform::notify::post_line;

/// Why a button's answer was not sent, each with the line that tells the owner what to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failed {
    /// 409: the request was answered already, here or elsewhere.
    Already,
    /// 401, or no saved session.
    SignIn,
    /// No answer, a timeout or a 5xx.
    Unreachable,
    /// Anything else: 404, 400, 403, a session the locked device can not read, a card the
    /// notification does not name, or a console it does not name or that is not remembered.
    OpenYard,
}

impl Failed {
    pub(crate) fn line(self) -> &'static str {
        match self {
            Failed::Already => "Not sent: already answered",
            Failed::SignIn => "Not sent: sign in to Yard",
            Failed::Unreachable => "Not sent: Yard unreachable",
            Failed::OpenYard => "Not sent: open Yard to answer",
        }
    }

    fn of(status: u16) -> Failed {
        match status {
            409 => Failed::Already,
            401 => Failed::SignIn,
            500..=599 => Failed::Unreachable,
            _ => Failed::OpenYard,
        }
    }
}

/// The session a press writes with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Session {
    /// The token kept in the Keychain for the console.
    Kept(String),
    /// None is kept: the owner never signed in, or signed out.
    Missing,
    /// The Keychain would not give it: the device is locked.
    Locked,
    /// A `--data-dir` copy keeps none: the client's token, if it holds one, goes.
    Unkept,
}

/// Reads the session kept for `origin`. Call it off the UI thread.
fn session(keychain: &Credentials, keep: bool, origin: &str) -> Session {
    if !keep {
        return Session::Unkept;
    }
    match keychain.read(&super::signin::service(origin)) {
        Err(_) => Session::Locked,
        Ok(kept) => kept
            .and_then(|c| String::from_utf8(c.secret().to_vec()).ok())
            .filter(|t| !t.is_empty())
            .map_or(Session::Missing, Session::Kept),
    }
}

/// Answers the permission card `card` (its post) at `origin` with `session`: reads the thread
/// that holds the post for its request's id, then `POST /api/permissions/<id>` with
/// `{"answer": "allow" | "deny", "note": ""}`, as the card does.
pub(crate) fn answer(
    fetch: &dyn Fetch,
    origin: &str,
    card: u64,
    allow: bool,
    session: Session,
) -> Result<(), Failed> {
    match session {
        Session::Kept(token) => fetch.set_token(origin, Some(token)),
        Session::Missing => return Err(Failed::SignIn),
        Session::Locked => return Err(Failed::OpenYard),
        Session::Unkept => {}
    }
    let read = fetch
        .get(&format!("{origin}/api/topics/{card}"))
        .map_err(|NoAnswer| Failed::Unreachable)?;
    if read.status != 200 {
        return Err(Failed::of(read.status));
    }
    let thread: Thread = serde_json::from_str(&read.body).map_err(|_| Failed::OpenYard)?;
    let request = thread
        .posts
        .into_iter()
        .find(|p| p.id == card)
        .and_then(|p| p.permission)
        .ok_or(Failed::OpenYard)?;
    let body = serde_json::json!({ "answer": if allow { "allow" } else { "deny" }, "note": "" });
    let url = format!("{origin}/api/permissions/{}", request.key());
    let written = fetch
        .send(Method::Json, &url, body.to_string().as_bytes())
        .map_err(|NoAnswer| Failed::Unreachable)?;
    let ok = serde_json::from_str::<serde_json::Value>(&written.body)
        .is_ok_and(|v| v["ok"] == serde_json::Value::Bool(true));
    match written.status {
        200 if ok => Ok(()),
        status => Err(Failed::of(status)),
    }
}

/// The origin as one console's address is compared: the scheme and host in lower case, no
/// trailing slash, and no `:443` on an https one, so the sealed origin and the remembered one
/// match whichever way the owner typed the address.
fn canonical(origin: &str) -> String {
    let lower = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    match lower.strip_suffix(":443") {
        Some(rest) if rest.starts_with("https://") => rest.to_owned(),
        _ => lower,
    }
}

/// The remembered console `named` is, as it was remembered. A card's id means something only
/// to the console that sent the notification (D-1124-2), so nothing else is looked up.
fn remembered(st: &State, named: &str) -> Option<String> {
    let named = canonical(named);
    super::notify::kept_origins(st).find(|o| canonical(o) == named)
}

/// A press on "Allow once" (`allow`) or "Deny" for the card the notification names, at the
/// console the notification came from (`origin`, sealed with its title). Nothing is sent, and
/// the fourth line shows, when the notification names no card or no console, or its console is
/// no longer remembered (D-1124-2).
pub(super) fn pressed(st: &mut State, allow: bool, card: Option<u64>, origin: Option<String>) {
    let (Some(card), Some(origin)) = (card, origin.and_then(|o| remembered(st, &o))) else {
        post_line(Failed::OpenYard.line());
        finished();
        return;
    };
    let (keychain, keep) = (st.keychain.clone(), st.keep_session);
    let started = super::run(
        st,
        move |fetch| {
            answer(
                fetch,
                &origin,
                card,
                allow,
                session(&keychain, keep, &origin),
            )
        },
        |_, got, _| {
            if let Err(failed) = got {
                post_line(failed.line());
            }
            finished();
        },
    );
    if !started {
        post_line(Failed::OpenYard.line());
        finished();
    }
}

#[cfg(test)]
thread_local! {
    /// Presses that have ended, here or in a line posted: what a test waits on.
    static ENDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts a press that has ended, for the tests to wait on; no-op in the app.
fn finished() {
    #[cfg(test)]
    ENDED.with(|n| n.set(n.get() + 1));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use serde_json::{Value, json};

    use super::*;
    use crate::fixtures::Fake;
    use crate::fixtures::thread::THREADS;
    use crate::platform::notify::posted;
    use crate::ui::settings::tests::sent;
    use crate::ui_tests::{KEPT, PHONE, has, texts, until};

    const OTHER: &str = "https://other.example";

    /// Thread 10 with post 19, a permission card whose request is 7, served as the thread the app
    /// shows and, at `/api/topics/19`, as the one a press reads for post 19.
    fn card(fake: &Fake) {
        let body = THREADS.iter().find(|(t, _)| *t == 10).unwrap().1;
        let mut thread: Value = serde_json::from_str(body).unwrap();
        let mut p = thread["posts"][0].clone();
        p["id"] = json!(19);
        p["kind"] = json!("permission");
        p["permission"] = json!({
            "id": 7, "tool": "Bash", "input": "systemctl restart queue",
            "asked_at": 1796213200000_i64, "state": "waiting"
        });
        thread["posts"].as_array_mut().unwrap().push(p);
        fake.serve("/api/topics/10", thread.to_string());
        fake.serve("/api/topics/19", thread.to_string());
    }

    /// The app with the card's thread open, `KEPT` remembered as a console the device is kept
    /// on, and `token` as its saved session.
    fn app(fake: &Arc<Fake>, token: Option<&str>) -> Runtime<State> {
        let mut rt = crate::ui::thread::tests::opened(fake, PHONE, 10);
        assert!(waiting(&rt), "the card shows waiting");
        rt.update(|st, _| {
            super::super::notify::remember_device(st, KEPT, 5);
            if let Some(token) = token {
                st.keychain
                    .write(&crate::ui::signin::service(KEPT), KEPT, token.as_bytes())
                    .unwrap();
            }
        });
        rt
    }

    /// The card in the app is still unanswered: its buttons show and no answer is written on it.
    fn waiting(rt: &Runtime<State>) -> bool {
        has(rt, "allow-19")
            && has(rt, "deny-19")
            && !texts(rt)
                .iter()
                .any(|t| t.starts_with("Allowed") || t.starts_with("Denied"))
    }

    /// Presses a button as a notification names it, and waits until the press has ended: its
    /// line posted, or its answer landed.
    fn press(
        rt: &mut Runtime<State>,
        allow: bool,
        card: Option<u64>,
        origin: Option<&str>,
    ) -> Vec<String> {
        let (lines, ended) = (posted().len(), ENDED.with(|n| n.get()));
        let origin = origin.map(str::to_owned);
        rt.update(move |st, _| pressed(st, allow, card, origin));
        until(rt, |_| ENDED.with(|n| n.get()) > ended);
        posted()[lines..].to_vec()
    }

    fn permission_writes(fake: &Fake) -> Vec<(String, Value)> {
        sent(fake)
            .into_iter()
            .filter(|(url, _)| url.contains("/api/permissions/"))
            .collect()
    }

    fn reads_of_19(fake: &Fake) -> usize {
        fake.asked()
            .iter()
            .filter(|url| url.ends_with("/api/topics/19"))
            .count()
    }

    #[test]
    fn allow_once_and_deny_write_the_answer_as_the_card_does() {
        let fake = Arc::new(Fake::console());
        card(&fake);
        let mut rt = app(&fake, Some("tok"));
        assert_eq!(
            press(&mut rt, true, Some(19), Some(KEPT)),
            Vec::<String>::new()
        );
        assert_eq!(
            press(&mut rt, false, Some(19), Some(KEPT)),
            Vec::<String>::new()
        );
        let url = format!("{KEPT}/api/permissions/7");
        assert_eq!(
            permission_writes(&fake),
            [
                (url.clone(), json!({"answer": "allow", "note": ""})),
                (url, json!({"answer": "deny", "note": ""})),
            ]
        );
        assert_eq!(
            fake.token(KEPT).as_deref(),
            Some("tok"),
            "the kept session goes"
        );
    }

    #[test]
    fn each_failed_write_posts_its_line_and_leaves_the_card_unanswered() {
        for (status, line) in [
            (409, "Not sent: already answered"),
            (401, "Not sent: sign in to Yard"),
            (500, "Not sent: Yard unreachable"),
            (503, "Not sent: Yard unreachable"),
            (404, "Not sent: open Yard to answer"),
            (400, "Not sent: open Yard to answer"),
            (403, "Not sent: open Yard to answer"),
        ] {
            let fake = Arc::new(Fake::console());
            card(&fake);
            fake.answer_writes(status, r#"{"error":"boom"}"#);
            let mut rt = app(&fake, Some("tok"));
            assert_eq!(
                press(&mut rt, true, Some(19), Some(KEPT)),
                [line],
                "{status}"
            );
            assert_eq!(permission_writes(&fake).len(), 1, "one try: {status}");
            assert!(waiting(&rt), "the card stays unanswered: {status}");
        }
        // A write that never arrives, and one whose answer is lost.
        for stored in [false, true] {
            let fake = Arc::new(Fake::console());
            card(&fake);
            fake.lose_writes(stored);
            let mut rt = app(&fake, Some("tok"));
            assert_eq!(
                press(&mut rt, false, Some(19), Some(KEPT)),
                ["Not sent: Yard unreachable"],
                "stored: {stored}"
            );
            assert!(waiting(&rt), "the card stays unanswered: {stored}");
        }
    }

    #[test]
    fn a_read_that_fails_posts_its_line_and_writes_nothing() {
        for (status, line) in [
            (0, "Not sent: Yard unreachable"),
            (502, "Not sent: Yard unreachable"),
            (401, "Not sent: sign in to Yard"),
            (403, "Not sent: open Yard to answer"),
        ] {
            let fake = Arc::new(Fake::console());
            card(&fake);
            fake.fail_reads("/api/topics/19", Some(status));
            let mut rt = app(&fake, Some("tok"));
            assert_eq!(
                press(&mut rt, true, Some(19), Some(KEPT)),
                [line],
                "{status}"
            );
            assert!(permission_writes(&fake).is_empty(), "{status}");
            assert!(waiting(&rt), "{status}");
        }
        // A post that is not a permission card, or no thread holds.
        let fake = Arc::new(Fake::console());
        card(&fake);
        let mut rt = app(&fake, Some("tok"));
        assert_eq!(
            press(&mut rt, true, Some(424242), Some(KEPT)),
            ["Not sent: open Yard to answer"]
        );
        assert!(permission_writes(&fake).is_empty());
    }

    #[test]
    fn with_no_session_the_owner_is_asked_to_sign_in() {
        let fake = Arc::new(Fake::console());
        card(&fake);
        let mut rt = app(&fake, None);
        assert_eq!(
            press(&mut rt, true, Some(19), Some(KEPT)),
            ["Not sent: sign in to Yard"]
        );
        assert!(permission_writes(&fake).is_empty());
    }

    #[test]
    fn a_session_the_locked_device_can_not_read_sends_nothing() {
        let fake = Fake::console();
        card(&fake);
        assert_eq!(
            answer(&fake, KEPT, 19, true, Session::Locked),
            Err(Failed::OpenYard)
        );
        assert_eq!(
            answer(&fake, KEPT, 19, true, Session::Missing),
            Err(Failed::SignIn)
        );
        assert!(fake.written().is_empty());
        assert!(fake.asked().is_empty(), "not even the thread is read");
        // A `--data-dir` copy sends with whatever the client holds.
        assert_eq!(answer(&fake, KEPT, 19, false, Session::Unkept), Ok(()));
        assert_eq!(fake.token(KEPT), None);
    }

    /// Finding 5235: a notification from console B, delivered, and B taken back since (so A is
    /// the one console remembered), with a waiting permission on A under the same card id.
    #[test]
    fn a_notification_from_a_console_no_longer_remembered_sends_nothing() {
        let fake = Arc::new(Fake::console());
        card(&fake);
        let mut rt = app(&fake, Some("tok"));
        let reads = reads_of_19(&fake);
        assert_eq!(
            press(&mut rt, true, Some(19), Some(OTHER)),
            ["Not sent: open Yard to answer"]
        );
        assert_eq!(
            press(&mut rt, false, Some(19), Some(OTHER)),
            ["Not sent: open Yard to answer"]
        );
        assert!(permission_writes(&fake).is_empty(), "nothing is written");
        assert_eq!(reads_of_19(&fake), reads, "the card is not looked up on A");
        assert!(waiting(&rt));
    }

    #[test]
    fn a_notification_that_names_no_console_or_no_card_sends_nothing() {
        let fake = Arc::new(Fake::console());
        card(&fake);
        let mut rt = app(&fake, Some("tok"));
        let reads = reads_of_19(&fake);
        for (card, origin) in [(Some(19), None), (None, Some(KEPT)), (None, None)] {
            assert_eq!(
                press(&mut rt, true, card, origin),
                ["Not sent: open Yard to answer"],
                "{card:?} {origin:?}"
            );
        }
        assert!(permission_writes(&fake).is_empty());
        assert_eq!(reads_of_19(&fake), reads);
    }

    #[test]
    fn with_two_consoles_remembered_the_button_goes_to_the_one_that_sent_it() {
        let fake = Arc::new(Fake::console());
        card(&fake);
        let mut rt = app(&fake, Some("tok"));
        rt.update(|st, _| super::super::notify::remember_device(st, OTHER, 7));
        // However the console's address was spelled when its payload was sealed.
        for spelled in [
            KEPT.to_owned(),
            KEPT.to_uppercase(),
            format!("{KEPT}/"),
            format!("{KEPT}:443"),
        ] {
            assert_eq!(
                press(&mut rt, true, Some(19), Some(&spelled)),
                Vec::<String>::new(),
                "{spelled}"
            );
        }
        let url = format!("{KEPT}/api/permissions/7");
        assert_eq!(permission_writes(&fake).len(), 4);
        assert!(permission_writes(&fake).iter().all(|(u, _)| *u == url));
        assert!(fake.asked().iter().all(|u| !u.starts_with(OTHER)));
    }

    #[test]
    fn a_console_is_compared_by_its_canonical_origin() {
        assert_eq!(canonical("HTTPS://Box.Example:443/"), "https://box.example");
        assert_eq!(canonical(" https://box.example "), "https://box.example");
        assert_eq!(
            canonical("https://box.example:8443"),
            "https://box.example:8443"
        );
        assert_eq!(
            canonical("http://box.example:443"),
            "http://box.example:443"
        );
        assert_ne!(
            canonical("https://box.example"),
            canonical("https://boxx.example")
        );
    }
}
