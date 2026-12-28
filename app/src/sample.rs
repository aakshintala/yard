//! What the web build reads through: the console's made-up fixtures, and no Yard (app.md,
//! "The web"). A read a fixture holds is answered from it; every other read, and every write,
//! upload and sign-in call, is answered "not available yet".

use std::sync::Arc;

#[cfg(target_arch = "wasm32")]
use rune::App;
use rune::prefs::Prefs;

use crate::client::{Answer, Bytes, Fetch, Method, NoAnswer};
use crate::fixtures;
use crate::ui::{self, Device, State};

/// The address the web build's reads are asked of. No such host exists, and it is never saved:
/// a later build that makes real calls must not start on it.
pub(crate) const ORIGIN: &str = "https://sample.invalid";

/// The refusal: 501, never 401, which would open sign-in.
const STATUS: u16 = 501;
const REFUSAL: &str = r#"{"ok":false,"error":"not_available","detail":"not available yet"}"#;

fn refused() -> Result<Answer, NoAnswer> {
    Ok(Answer {
        status: STATUS,
        body: REFUSAL.to_owned(),
    })
}

/// The sample data's `Fetch`.
pub(crate) struct Sample;

impl Fetch for Sample {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        match fixtures::serve(&fixtures::path(url)) {
            Some(body) => Ok(Answer {
                status: 200,
                body: body.to_owned(),
            }),
            None => refused(),
        }
    }

    fn get_bytes(&self, _url: &str) -> Result<Bytes, NoAnswer> {
        Ok(Bytes {
            status: STATUS,
            body: REFUSAL.as_bytes().to_vec(),
        })
    }

    fn send_with(
        &self,
        _method: Method,
        _url: &str,
        _body: &[u8],
        _headers: &[(&str, &str)],
    ) -> Result<Answer, NoAnswer> {
        refused()
    }

    fn upload(
        &self,
        _url: &str,
        _name: &str,
        _body: &[u8],
        _sent: &(dyn Fn(u64) + Sync),
    ) -> Result<Answer, NoAnswer> {
        refused()
    }

    fn send_signed(&self, _url: &str, _body: &[u8], _challenge: &str) -> Result<Answer, NoAnswer> {
        refused()
    }
}

/// Settings held in memory, with [`ORIGIN`] kept in them, so that the app opens on Home and
/// nothing is written to the browser's storage.
pub(crate) fn prefs() -> Prefs {
    let mut prefs = Prefs::memory();
    ui::keep_origin(&mut prefs, ORIGIN);
    prefs
}

/// The app as the web build runs it.
#[cfg(target_arch = "wasm32")]
pub(crate) fn app() -> App<State> {
    ui::app(Arc::new(Sample), prefs(), Device::this())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::nav;

    fn assert_refused(answer: Result<Answer, NoAnswer>) {
        let answer = answer.expect("an answer");
        assert_eq!((answer.status, answer.body.as_str()), (501, REFUSAL));
    }

    #[test]
    fn a_read_with_a_fixture_answers_it_and_all_else_is_not_available_yet() {
        let url = |path: &str| format!("{ORIGIN}{path}");
        let answer = Sample.get(&url("/api/nav")).expect("an answer");
        assert_eq!((answer.status, answer.body.as_str()), (200, nav::NAV));
        // A read a signed-in console alone gives: the sample needs no session.
        assert_eq!(Sample.get_session(&url("/api/nav")).unwrap().status, 200);

        assert_refused(Sample.get(&url("/api/no-such-read")));
        assert_refused(Sample.send(Method::Post, &url("/api/topics"), b"{}"));
        assert_refused(Sample.send(Method::Post, &url("/auth/challenge"), b"{}"));
        assert_refused(Sample.send_signed(&url("/api/settings"), b"{}", "c-1"));
        assert_refused(Sample.upload(&url("/api/files"), "a.png", b"a", &|_| {}));
        let bytes = Sample.get_bytes(&url("/api/files/1")).expect("an answer");
        assert_eq!(
            (bytes.status, bytes.body),
            (501, REFUSAL.as_bytes().to_vec())
        );
    }

    #[test]
    fn the_web_build_opens_on_home_with_no_session_asked_for() {
        let st = State::new(Arc::new(Sample), prefs(), Device::this(), None);
        assert_eq!(st.kept().as_deref(), Some(ORIGIN));
        assert!(st.opens_on_home());
    }
}
