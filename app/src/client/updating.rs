//! Writes refused during an update: recognise the refusal, retain the exact request and retry
//! only that request. Reads and unknown outcomes are never retried here. The app supplies the
//! pause (off the UI thread), cancellation and the status line through [`Waiting`]'s callbacks.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::{Answer, Bytes, Fetch, Method, NoAnswer};

#[cfg(test)]
mod tests;

/// The owner's line while a refused write waits.
pub const LINE: &str = "Yard is updating. Your write is kept and will be sent automatically.";

/// A coded update refusal, or the older console's 409 and exact deploy refusal text.
/// Other 409s (a stale answer, a revision conflict, or a confirm) must reach the caller.
pub fn refused(answer: &Answer) -> bool {
    let Ok(body) = serde_json::from_str::<serde_json::Value>(&answer.body) else {
        return false;
    };
    let error = body["error"].as_str().unwrap_or_default();
    if !(200..300).contains(&answer.status) && error == "deploying" {
        return true;
    }
    answer.status == 409
        && error.contains(" is not finished, so nothing was done: ")
        && error.ends_with("try again once `yard deploy status` shows it finished")
}

/// One piece of UI work's client. `pause` waits without blocking the UI and returns false
/// when the app is gone. `changed` shows/hides its updating line; separate waiting writes
/// each own one such notification, so finishing one cannot hide another's line.
pub struct Waiting<'a> {
    fetch: &'a dyn Fetch,
    pause: &'a (dyn Fn(Duration) -> bool + Send + Sync),
    changed: &'a (dyn Fn(bool) + Send + Sync),
    active: AtomicBool,
}

impl<'a> Waiting<'a> {
    pub fn new(
        fetch: &'a dyn Fetch,
        pause: &'a (dyn Fn(Duration) -> bool + Send + Sync),
        changed: &'a (dyn Fn(bool) + Send + Sync),
    ) -> Self {
        Self {
            fetch,
            pause,
            changed,
            active: AtomicBool::new(false),
        }
    }

    fn retry(
        &self,
        mut send: impl FnMut() -> Result<Answer, NoAnswer>,
    ) -> Result<Answer, NoAnswer> {
        let mut attempt = 0;
        loop {
            let answer = send()?;
            // A success, a stale answer and an unknown outcome all end this retry loop.
            if !refused(&answer) || !self.wait_updating(attempt) {
                return Ok(answer);
            }
            attempt = attempt.saturating_add(1);
        }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.active.load(Ordering::Relaxed) {
            (self.changed)(false);
        }
    }
}

impl Fetch for Waiting<'_> {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.fetch.get(url)
    }
    fn get_slow(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.fetch.get_slow(url)
    }
    fn get_session(&self, url: &str) -> Result<Answer, NoAnswer> {
        self.fetch.get_session(url)
    }
    fn get_bytes(&self, url: &str) -> Result<Bytes, NoAnswer> {
        self.fetch.get_bytes(url)
    }
    fn set_token(&self, origin: &str, token: Option<String>) {
        self.fetch.set_token(origin, token)
    }

    fn send(&self, method: Method, url: &str, body: &[u8]) -> Result<Answer, NoAnswer> {
        self.retry(|| self.fetch.send(method, url, body))
    }

    fn send_with(
        &self,
        method: Method,
        url: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> Result<Answer, NoAnswer> {
        // A one-use header expires or is consumed even by some refusals. signed::write
        // retries the whole signed operation, getting a fresh challenge each time.
        if headers.iter().any(|(name, _)| {
            name.eq_ignore_ascii_case("X-Yard-Challenge")
                || name.eq_ignore_ascii_case("X-Yard-Assertion")
        }) {
            self.fetch.send_with(method, url, body, headers)
        } else {
            self.retry(|| self.fetch.send_with(method, url, body, headers))
        }
    }

    fn send_signed(&self, url: &str, body: &[u8], challenge: &str) -> Result<Answer, NoAnswer> {
        self.fetch.send_signed(url, body, challenge)
    }

    fn upload(
        &self,
        url: &str,
        name: &str,
        body: &[u8],
        sent: &(dyn Fn(u64) + Sync),
    ) -> Result<Answer, NoAnswer> {
        self.retry(|| self.fetch.upload(url, name, body, sent))
    }

    fn wait_updating(&self, attempt: u32) -> bool {
        if !self.active.swap(true, Ordering::Relaxed) {
            (self.changed)(true);
        }
        (self.pause)(Duration::from_secs((1u64 << attempt.min(3)).min(5)))
    }
}
