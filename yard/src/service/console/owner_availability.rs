//! The owner's availability, readable and writable only by an owner session.

use crate::StoreConfig;
use crate::store::Store;
use serde::Deserialize;
use serde_json::json;

use super::{Answer, Console, Request, passkey, writes};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    available: bool,
}

impl Console {
    pub(super) fn owner_availability(
        &self,
        request: &Request<'_>,
        by: Option<&passkey::Admitted>,
    ) -> Answer {
        if matches!(request.method, "GET" | "HEAD") {
            let store = Store::open_configured(&self.config.get(), self.clock.clone());
            return match store.and_then(|store| {
                if !self.signed_in(&store, request)? {
                    return Ok(None);
                }
                Ok(Some(store.owner_availability()?))
            }) {
                Ok(Some(state)) => Answer::json(200, &json!(state)),
                Ok(None) => Answer::error(403, true),
                Err(error) => writes::Refusal::from(error).answer(),
            };
        }
        if let ("POST", Some(by)) = (request.method, by) {
            let json = request
                .content_type
                .and_then(|v| v.split(';').next())
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"));
            if !json {
                return writes::Refusal::new(
                    415,
                    "send the body as Content-Type: application/json",
                )
                .answer();
            }
            let change: Change = match serde_json::from_slice(request.body) {
                Ok(value) => value,
                Err(error) => return writes::Refusal::new(400, error.to_string()).answer(),
            };
            let result = Store::open_configured(&self.config.get(), self.clock.clone())
                .map_err(writes::Refusal::from)
                .and_then(|store| {
                    by.run(&store, || {
                        Ok((json!(store.set_owner_availability(change.available)?), None))
                    })
                });
            return match result {
                Ok(value) => Answer::json(
                    200,
                    &json!({"ok": true, "available": value["available"], "changed_at": value["changed_at"]}),
                ),
                Err(refusal) => refusal.answer(),
            };
        }
        let mut answer = Answer::error(405, true);
        answer.allow = Some("GET, HEAD, POST");
        answer
    }
}
