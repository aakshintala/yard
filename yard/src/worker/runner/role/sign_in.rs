//! The Claude sign-in a target machine's roles share (role-machines.md
//! section 4): read from the role's own `harness.env` each time a session,
//! a probe or a check starts, so a replaced token needs no restart. Edited
//! for which names are taken from that file.

use std::path::Path;

/// The one sign-in name taken from `harness.env`.
pub(in crate::worker::runner) const TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";
/// The day the token was made, which `role-machine.py sign-in` writes.
const MADE: &str = "YARD_CLAUDE_SIGN_IN_MADE";

/// Has no `Debug`: the token is never printed.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SignIn {
    pub(crate) token: String,
    /// `YYYY-MM-DD`; `None` when the file names no such day.
    pub(crate) made: Option<String>,
}

impl SignIn {
    /// The sign-in kept in `home`, or `None` when it keeps none. The file is
    /// never sourced: it belongs to the role and may hold other settings or
    /// shell syntax.
    pub(crate) fn read(home: &Path) -> Result<Option<SignIn>, String> {
        match std::fs::read_to_string(home.join(".config/yard/harness.env")) {
            Ok(text) => Ok(SignIn::parse(&text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("cannot read the role's sign-in: {error}")),
        }
    }

    fn parse(text: &str) -> Option<SignIn> {
        let value = |name: &str| {
            text.lines()
                .filter_map(|line| line.strip_prefix(name)?.strip_prefix('='))
                .map(str::trim)
                .rfind(|value| !value.is_empty() && !value.contains('\0'))
        };
        Some(SignIn {
            token: value(TOKEN)?.to_string(),
            made: value(MADE).filter(|day| is_day(day)).map(str::to_string),
        })
    }
}

/// Whether `text` has the shape `YYYY-MM-DD`.
fn is_day(text: &str) -> bool {
    text.len() == 10
        && text.bytes().enumerate().all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}
