//! Revision-checked title and body writes for the ticket page (console-api.md, Tickets).

use serde_json::{Value, json};

use super::picture::{WriteError, read_reply};
use super::{Fetch, Method, NoAnswer};

/// The fields which actually differ from the ticket as last seen.
#[derive(Debug, Clone)]
pub(crate) struct Edit {
    pub(crate) at: i64,
    pub(crate) title: Option<String>,
    pub(crate) body: Option<String>,
    pub(crate) running: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Edited {
    Done,
    Confirm(Vec<String>),
    Stale {
        revision: i64,
        title: String,
        body: String,
    },
}

/// Send the owner's edit. A conflict carries the new version without discarding the draft.
pub(crate) fn send(
    fetch: &dyn Fetch,
    origin: &str,
    id: &str,
    edit: &Edit,
) -> Result<Edited, WriteError> {
    if !super::ticket::is_id(id) {
        return Err(WriteError::Refused("Not a ticket id".into()));
    }
    let mut body = json!({"at": edit.at});
    if let Some(title) = &edit.title {
        body["title"] = json!(title);
    }
    if let Some(text) = &edit.body {
        body["body"] = json!(text);
    }
    if edit.running {
        body["running"] = json!(true);
    }
    let bytes = body.to_string();
    let answer = fetch
        .send(
            Method::Json,
            &format!("{origin}/api/tickets/{id}/edit"),
            bytes.as_bytes(),
        )
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    if answer.status == 409
        && let Ok(v) = serde_json::from_str::<Value>(&answer.body)
    {
        match v["error"].as_str() {
            Some("stale") => {
                if let (Some(revision), Some(title), Some(body)) = (
                    v["revision"].as_i64(),
                    v["title"].as_str(),
                    v["body"].as_str(),
                ) {
                    return Ok(Edited::Stale {
                        revision,
                        title: title.into(),
                        body: body.into(),
                    });
                }
            }
            Some("confirm") => {
                if let Some(reasons) = v["detail"].as_array() {
                    return Ok(Edited::Confirm(
                        reasons
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect(),
                    ));
                }
            }
            _ => {}
        }
    }
    read_reply(answer).map(|_| Edited::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn sends_only_changed_fields_and_preserves_conflicts() {
        let fake = Fake::console();
        let mut edit = Edit {
            at: 7,
            title: Some("New".into()),
            body: None,
            running: false,
        };
        assert_eq!(send(&fake, "https://y", "t-1", &edit), Ok(Edited::Done));
        assert_eq!(
            serde_json::from_slice::<Value>(&fake.written()[0].2).unwrap(),
            json!({"at":7,"title":"New"})
        );
        fake.answer_writes(
            409,
            r#"{"error":"stale","revision":8,"title":"Theirs","body":"Their text"}"#,
        );
        assert_eq!(
            send(&fake, "https://y", "t-1", &edit),
            Ok(Edited::Stale {
                revision: 8,
                title: "Theirs".into(),
                body: "Their text".into()
            })
        );
        fake.answer_writes(
            409,
            r#"{"error":"confirm","detail":["The running job keeps the old text"]}"#,
        );
        edit.running = true;
        assert_eq!(
            send(&fake, "https://y", "t-1", &edit),
            Ok(Edited::Confirm(vec![
                "The running job keeps the old text".into()
            ]))
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&fake.written()[2].2).unwrap(),
            json!({"at":7,"title":"New","running":true})
        );
    }
}
