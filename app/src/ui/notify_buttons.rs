//! "Allow once" and "Deny" on a permission card's notification (app.md, Encrypted
//! notifications; D-1124-1). A press reads the card's thread for its request, writes the answer
//! as the card does, and on a failed write posts one notification with a fixed line. The card in
//! the app is not touched: it shows its real state when the owner opens it.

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
    /// notification does not name, or another console's device still remembered.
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

/// A press on "Allow once" (`allow`) or "Deny" for the card the notification names. A card's id
/// means something only to the console that sent it, and a notification does not say which:
/// while another console's device is still remembered, nothing is written (D-1124-1).
pub(super) fn pressed(st: &mut State, allow: bool, card: Option<u64>) {
    let Some(origin) = st.kept() else {
        post_line(Failed::SignIn.line());
        return;
    };
    let one_console = super::notify::kept_origins(st).all(|o| o == origin);
    let Some(card) = card.filter(|_| one_console) else {
        post_line(Failed::OpenYard.line());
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
        },
    );
    if !started {
        post_line(Failed::OpenYard.line());
    }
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
    use crate::ui_tests::{KEPT, PHONE, kept, runtime, until};

    /// Thread 10 with post 19, a permission card whose request is 7.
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
        fake.serve("/api/topics/19", thread.to_string());
    }

    fn app(fake: &Arc<Fake>, token: Option<&str>) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
        if let Some(token) = token {
            rt.update(|st, _| {
                st.keychain
                    .write(&crate::ui::signin::service(KEPT), KEPT, token.as_bytes())
                    .unwrap();
            });
        }
        rt
    }

    /// Presses a button and waits for what it ends in: a write recorded and landed, or a line.
    fn press(rt: &mut Runtime<State>, fake: &Fake, allow: bool, card: Option<u64>) -> Vec<String> {
        let (lines, writes) = (posted().len(), fake.written().len());
        rt.update(|st, _| pressed(st, allow, card));
        until(rt, |_| {
            posted().len() > lines || fake.written().len() > writes
        });
        // A write that went lands its answer on a later frame: let it, so a line it posts shows.
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        posted()[lines..].to_vec()
    }

    fn permission_writes(fake: &Fake) -> Vec<(String, Value)> {
        sent(fake)
            .into_iter()
            .filter(|(url, _)| url.contains("/api/permissions/"))
            .collect()
    }

    #[test]
    fn allow_once_and_deny_write_the_answer_as_the_card_does() {
        let fake = Arc::new(Fake::console());
        card(&fake);
        let mut rt = app(&fake, Some("tok"));
        assert_eq!(press(&mut rt, &fake, true, Some(19)), Vec::<String>::new());
        assert_eq!(press(&mut rt, &fake, false, Some(19)), Vec::<String>::new());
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
    fn each_failed_write_posts_its_line_and_leaves_the_card() {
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
            assert_eq!(press(&mut rt, &fake, true, Some(19)), [line], "{status}");
            assert_eq!(permission_writes(&fake).len(), 1, "one try: {status}");
        }
        // A write that never arrives, and one whose answer is lost.
        for stored in [false, true] {
            let fake = Arc::new(Fake::console());
            card(&fake);
            fake.lose_writes(stored);
            let mut rt = app(&fake, Some("tok"));
            let lines = posted().len();
            rt.update(|st, _| pressed(st, false, Some(19)));
            until(&mut rt, |_| posted().len() > lines);
            assert_eq!(posted()[lines..], ["Not sent: Yard unreachable"]);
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
            assert_eq!(press(&mut rt, &fake, true, Some(19)), [line], "{status}");
            assert!(permission_writes(&fake).is_empty(), "{status}");
        }
        // A post that is not a permission card, or no thread holds.
        let fake = Arc::new(Fake::console());
        let mut rt = app(&fake, Some("tok"));
        assert_eq!(
            press(&mut rt, &fake, true, Some(424242)),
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
            press(&mut rt, &fake, true, Some(19)),
            ["Not sent: sign in to Yard"]
        );
        assert!(fake.written().is_empty());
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

    #[test]
    fn another_consoles_device_still_remembered_writes_nothing() {
        let fake = Arc::new(Fake::console());
        card(&fake);
        let mut rt = app(&fake, Some("tok"));
        rt.update(|st, _| super::super::notify::remember_device(st, "https://other.example", 7));
        assert_eq!(
            press(&mut rt, &fake, true, Some(19)),
            ["Not sent: open Yard to answer"]
        );
        assert!(fake.written().is_empty());
        // A notification that names no card can not be answered.
        let mut rt = app(&fake, Some("tok"));
        assert_eq!(
            press(&mut rt, &fake, false, None),
            ["Not sent: open Yard to answer"]
        );
    }
}
