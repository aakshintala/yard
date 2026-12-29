//! The web build's invented showcase and its polite refusals (app.md, "The web").

use std::sync::{Arc, OnceLock};

#[cfg(target_arch = "wasm32")]
use rune::App;
use rune::prefs::Prefs;

use crate::client::{Answer, Bytes, Fetch, Method, NoAnswer};
use crate::showcase_tests::Showcase;
use crate::ui::{self, Device, State};

/// The address the web build's reads are asked of. No such host exists, and it is never saved:
/// a later build that makes real calls must not start on it.
pub(crate) const ORIGIN: &str = "https://sample.invalid";

/// The refusal: 501, never 401, which would open sign-in.
const STATUS: u16 = 501;
const WRITE_REFUSAL: &str =
    r#"{"ok":false,"error":"not_available","detail":"This is a demo, so nothing is sent."}"#;
const READ_REFUSAL: &str =
    r#"{"ok":false,"error":"not_available","detail":"This isn't part of the demo."}"#;

fn refused() -> Result<Answer, NoAnswer> {
    Ok(Answer {
        status: STATUS,
        body: WRITE_REFUSAL.to_owned(),
    })
}

/// The sample data's `Fetch`.
pub(crate) struct Sample;

impl Sample {
    fn showcase() -> &'static Showcase {
        static SHOWCASE: OnceLock<Showcase> = OnceLock::new();
        SHOWCASE.get_or_init(|| Showcase::new(crate::profile::now_ms()))
    }
}

impl Fetch for Sample {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        Self::showcase().get(url)
    }

    fn get_bytes(&self, _url: &str) -> Result<Bytes, NoAnswer> {
        Ok(Bytes {
            status: STATUS,
            body: READ_REFUSAL.as_bytes().to_vec(),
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
    Sample::showcase();
    ui::app(Arc::new(Sample), prefs(), Device::this())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn assert_refused(answer: Result<Answer, NoAnswer>, detail: &str) {
        let answer = answer.expect("an answer");
        assert_eq!(answer.status, 501);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&answer.body).unwrap()["detail"],
            detail
        );
    }

    #[test]
    fn showcase_reads_and_refusals() {
        let url = |path: &str| format!("{ORIGIN}{path}");
        let answer = Sample.get(&url("/api/nav")).expect("an answer");
        assert_eq!(answer.status, 200);
        assert!(answer.body.contains("Orchard"));
        assert_eq!(Sample.get_session(&url("/api/nav")).unwrap().status, 200);

        assert_refused(
            Sample.get(&url("/api/no-such-read")),
            "This isn't part of the demo.",
        );
        for answer in [
            Sample.send(Method::Post, &url("/api/topics"), b"{}"),
            Sample.send(Method::Post, &url("/auth/challenge"), b"{}"),
            Sample.send_signed(&url("/api/settings"), b"{}", "c-1"),
            Sample.upload(&url("/api/files"), "a.png", b"a", &|_| {}),
        ] {
            assert_refused(answer, "This is a demo, so nothing is sent.");
        }
        let bytes = Sample.get_bytes(&url("/api/files/1")).expect("an answer");
        assert_eq!(
            (bytes.status, bytes.body),
            (501, READ_REFUSAL.as_bytes().to_vec())
        );
    }

    #[test]
    fn the_web_build_opens_on_home_with_no_session_asked_for() {
        let st = State::new(Arc::new(Sample), prefs(), Device::this(), None);
        assert_eq!(st.kept().as_deref(), Some(ORIGIN));
        assert!(st.opens_on_home());
    }
}
