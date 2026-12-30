//! The session log's reads on the console API (`docs/design/harness.md`,
//! section 3; ticket H8): `GET /api/tickets/{id}/sessions`,
//! `GET /api/sessions/{run}/events?after=<n>` and
//! `GET /api/sessions/search?q=`.
//!
//! Like every console read these want a reader, and they are the only
//! reads a job's token reaches: the owner's console session (cookie or
//! bearer), or a bearer that is a live lane's token or a running
//! activation's, as the network API takes them. The
//! readers of section 3 apply by that token, as they do to
//! `yard session list`, `show` and `search`: 401 with neither, 403 for a
//! reader the store refuses.
//!
//! Holds: The console's reads of the session log.
//!
//! Edit it for: `GET /api/tickets/{id}/sessions`, `GET
//! /api/sessions/{run}/events`, `GET /api/sessions/search`
//! (`docs/design/harness.md`, section 3).

use crate::StoreConfig;
use serde_json::{Value, json};

use super::passkey::sign_in;
use super::writes::Refusal;
use super::{Console, Request};
use crate::service::actor;
use crate::store::{RunFilter, Store};
use crate::types::TicketId;

/// A session log route, by its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    Ticket(TicketId),
    Events(i64),
    Search,
}

impl Route {
    pub(crate) fn of(path: &str) -> Option<Route> {
        if path == "/api/sessions/search" {
            return Some(Route::Search);
        }
        if let Some(id) = path
            .strip_prefix("/api/tickets/")
            .and_then(|rest| rest.strip_suffix("/sessions"))
        {
            return id.parse().ok().map(Route::Ticket);
        }
        path.strip_prefix("/api/sessions/")
            .and_then(|rest| rest.strip_suffix("/events"))
            .and_then(|run| run.parse().ok())
            .filter(|run| *run > 0)
            .map(Route::Events)
    }
}

/// `text` with `+` as a space and each `%XX` as its byte; None when it is
/// not UTF-8 or a `%` is not followed by two hex digits.
fn decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                at += 2;
            }
            byte => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8(out).ok()
}

/// The value of `name` in a query string, decoded.
fn param(query: &str, name: &str) -> Result<Option<String>, Refusal> {
    match query
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
    {
        Some(value) => decoded(value)
            .map(Some)
            .ok_or_else(|| Refusal::coded(400, "bad_request", &format!("{name} is not decodable"))),
        None => Ok(None),
    }
}

fn number(query: &str, name: &str) -> Result<Option<i64>, Refusal> {
    param(query, name)?
        .map(|value| {
            value
                .parse::<i64>()
                .map_err(|_| Refusal::coded(400, "bad_request", &format!("{name} is not a number")))
        })
        .transpose()
}

impl Console {
    /// The store, as the request's reader: the owner for a live console
    /// session; else the lane or activation a bearer token names.
    fn session_reader(&self, request: &Request<'_>) -> Result<Store, Refusal> {
        let store = Store::open_configured(&self.config.get(), self.clock.clone())?;
        let Some(token) = request.session else {
            return Err(sign_in("sign in, or send a job's token as a bearer"));
        };
        let hash = crate::service::owner::sha256_hex(token.as_bytes());
        if store.session(&hash)?.is_some() {
            return Ok(store.with_caller(crate::store::OWNER));
        }
        if !request.bearer {
            return Err(sign_in("sign in with your passkey"));
        }
        let Some(caller) = actor::resolve_bearer(&store, token, "console")? else {
            return Err(sign_in(
                "the bearer token is not a live session or job token",
            ));
        };
        let job = match &caller.token {
            actor::Presented::Valid(row) => row
                .scope
                .get("job")
                .and_then(|job| job.as_str())
                .map(str::to_string),
            _ => None,
        };
        let store = store.with_caller(&caller.actor.name());
        Ok(match job {
            Some(job) => store.with_caller_job(&job),
            None => store,
        })
    }

    /// Answer a session log route.
    pub(super) fn sessions(
        &self,
        request: &Request<'_>,
        route: &Route,
        query: &str,
    ) -> super::Answer {
        match self.session_read(request, route, query) {
            Ok(value) => super::Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    fn session_read(
        &self,
        request: &Request<'_>,
        route: &Route,
        query: &str,
    ) -> Result<Value, Refusal> {
        let store = self.session_reader(request)?;
        match route {
            Route::Ticket(ticket) => {
                let runs = store.list_session_runs(&RunFilter {
                    ticket: Some(*ticket),
                    ..RunFilter::default()
                })?;
                let runs = runs
                    .iter()
                    .map(|run| store.session_read(run))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(json!({ "ticket": ticket.to_string(), "runs": runs }))
            }
            Route::Events(run) => {
                let from = number(query, "after")?.map_or(0, |after| after.saturating_add(1));
                match store.show_session_run(*run, from, None)? {
                    Some((run, events)) => {
                        let repo = run
                            .ticket
                            .and_then(|t| store.ticket(t).ok())
                            .map(|t| t.repo);
                        let mut value =
                            json!({ "run": store.session_read(&run)?, "events": events });
                        value["run"]["repo"] = json!(repo);
                        Ok(value)
                    }
                    None => Err(Refusal::coded(404, "not_found", "no such run")),
                }
            }
            Route::Search => {
                let Some(words) = param(query, "q")?.filter(|q| !q.trim().is_empty()) else {
                    return Err(Refusal::coded(400, "bad_request", "give q, the words"));
                };
                let limit = number(query, "limit")?.map(|n| usize::try_from(n.max(0)).unwrap_or(0));
                let hits = store.search_session_log(
                    &words,
                    &RunFilter {
                        limit,
                        ..RunFilter::default()
                    },
                )?;
                // A hit's row names its ticket by id and title (console-api.md, Amendment 26).
                let hits = hits
                    .into_iter()
                    .map(|hit| {
                        let title = hit
                            .ticket
                            .and_then(|ticket| store.ticket(ticket).ok())
                            .map(|ticket| ticket.title);
                        let mut value = json!(hit);
                        value["title"] = json!(title);
                        value
                    })
                    .collect::<Vec<Value>>();
                Ok(json!({ "hits": hits }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_and_query_values_are_read() {
        assert_eq!(Route::of("/api/sessions/search"), Some(Route::Search));
        assert_eq!(
            Route::of("/api/tickets/t-4/sessions"),
            Some(Route::Ticket(TicketId(4)))
        );
        assert_eq!(
            Route::of("/api/sessions/12/events"),
            Some(Route::Events(12))
        );
        assert_eq!(Route::of("/api/sessions/x/events"), None);
        assert_eq!(Route::of("/api/tickets/t-4"), None);
        assert_eq!(
            param("a=1&q=two+words%21", "q").unwrap().as_deref(),
            Some("two words!")
        );
        assert!(param("q=%zz", "q").is_err());
    }
}
