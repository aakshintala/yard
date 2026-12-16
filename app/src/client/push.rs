//! `GET /api/push`: the part of the notification sheet the app draws so far, whether push to
//! the app is off and why (app.md, Notifications).

use serde::Deserialize;

use super::{Fetch, ReadError};

/// `GET <origin>/api/push`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<Push, ReadError> {
    super::read(fetch, &format!("{origin}/api/push"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Push {
    /// "Push to the app is off: set <names> in [console]", or why the key file was refused, as
    /// `yardd` words it; `None` while push to the app is set up.
    #[serde(default)]
    pub app_off: Option<String>,
    /// `app_off` is the key file refused.
    #[serde(default)]
    pub app_key_refused: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn push_reads_app_off_and_null_as_on() {
        let fake = Fake::console();
        let origin = "https://yard.example.ts.net";
        let off = "Push to the app is off: the key file can be read by others";
        fake.serve(
            "/api/push",
            format!(r#"{{"app_off":"{off}","app_key_refused":true,"devices":[]}}"#),
        );
        let p = get(&fake, origin).unwrap();
        assert_eq!(fake.asked(), [format!("{origin}/api/push")]);
        assert_eq!(p.app_off.as_deref(), Some(off));
        assert!(p.app_key_refused);
        fake.serve(
            "/api/push",
            r#"{"app_off":null,"app_key_refused":false,"devices":[]}"#,
        );
        assert_eq!(get(&fake, origin).unwrap().app_off, None);
    }
}
