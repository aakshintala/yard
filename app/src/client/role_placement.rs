//! Signed role placement and move requests. The caller must reconcile an unanswered write
//! before allowing it to be sent again.

use serde_json::{Value, json};

use super::picture::{WriteError, read_reply};
use super::{Fetch, signed};
use crate::platform::Passkey;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Done(String),
    Confirm(Vec<String>),
}

/// What a move says besides where to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Move {
    pub abandon_lost: bool,
    pub confirm: bool,
}

/// Send exactly one request. A confirmation response is not authorization to send again: the
/// owner must read and confirm it, with a fresh signed challenge.
pub(crate) fn send(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    role: &str,
    host: &str,
    subject: Option<&str>,
    moving: Option<Move>,
) -> Result<Outcome, WriteError> {
    let role = super::topics::escape(role);
    let action = if moving.is_some() { "move" } else { "host" };
    let mut body = json!({"host": host});
    if let Some(subject) = subject {
        body["subject"] = json!(subject);
    }
    if let Some(moving) = moving {
        body["abandon_lost"] = json!(moving.abandon_lost);
        body["confirm"] = json!(moving.confirm);
    }
    let answer = signed::write_answer(
        fetch,
        passkey,
        origin,
        &format!("/api/roles/{role}/{action}"),
        body.to_string().as_bytes(),
    )?;
    if answer.status == 409
        && let Ok(value) = serde_json::from_str::<Value>(&answer.body)
        && value["error"] == "confirm"
        && let Some(lines) = value["detail"].as_array()
        && lines.iter().all(Value::is_string)
    {
        return Ok(Outcome::Confirm(
            lines
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        ));
    }
    read_reply(answer).map(|reply| Outcome::Done(reply.text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, Passkeys};

    #[test]
    fn signed_move_waits_for_owner_confirmation_and_preserves_refusal() {
        let fake = Fake::console();
        let passkey = Passkeys::signing();
        fake.answer_writes(
            409,
            r#"{"ok":false,"error":"confirm","detail":["Starts fresh; files stay behind"]}"#,
        );
        assert_eq!(
            send(
                &fake,
                &passkey,
                "https://y",
                "role",
                "mac",
                Some("topic:3"),
                Some(Move {
                    abandon_lost: false,
                    confirm: false
                })
            ),
            Ok(Outcome::Confirm(vec![
                "Starts fresh; files stay behind".into()
            ]))
        );
        let body: Value = serde_json::from_slice(&fake.written()[0].2).unwrap();
        assert_eq!(
            body,
            json!({"host":"mac","subject":"topic:3","abandon_lost":false,"confirm":false})
        );
        fake.answer_writes(
            409,
            r#"{"ok":false,"error":"placement","detail":"Machine not available"}"#,
        );
        assert_eq!(
            send(
                &fake,
                &passkey,
                "https://y",
                "role",
                "mac",
                Some("topic:3"),
                Some(Move {
                    abandon_lost: false,
                    confirm: true
                })
            ),
            Err(WriteError::Refused("Machine not available".into()))
        );
        assert_eq!(fake.challenges().len(), 2);
    }
}
