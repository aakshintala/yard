//! Push-service stand-in for the app's opt-in real-daemon test build only.
//! Captures the actual APNs request payload; no network request or endpoint override.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use super::{Answer, Transport};

pub(crate) fn transport(live: Arc<dyn Transport>) -> Arc<dyn Transport> {
    match std::env::var_os("YARD_TEST_PUSH_CAPTURE") {
        Some(path) => Arc::new(Capture(PathBuf::from(path))),
        None => live,
    }
}

struct Capture(PathBuf);

impl Transport for Capture {
    fn send(&self, request: ureq::http::Request<Vec<u8>>) -> Result<Answer, String> {
        // The journey registers an app device, not a browser subscription.
        if request.version() != ureq::http::Version::HTTP_2 {
            return Err("the app journey expected APNs".into());
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0)
            .map_err(|e| e.to_string())?;
        file.write_all(request.body()).map_err(|e| e.to_string())?;
        file.write_all(b"\n").map_err(|e| e.to_string())?;
        Ok(Answer {
            status: 200,
            retry_after: None,
        })
    }
}
