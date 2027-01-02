//! Owner-only availability read and session change.

use super::picture::{WriteError, read_reply};
use super::{Fetch, Method, NoAnswer, ReadError};
use serde::Deserialize;

const PATH: &str = "/api/owner-availability";

#[derive(Deserialize)]
pub(crate) struct Availability {
    pub(crate) available: bool,
}

pub(crate) fn get(fetch: &dyn Fetch, origin: &str) -> Result<Availability, ReadError> {
    super::read(fetch, &format!("{origin}{PATH}"))
}

pub(crate) fn set(fetch: &dyn Fetch, origin: &str, available: bool) -> Result<bool, WriteError> {
    let body = format!("{{\"available\":{available}}}");
    let answer = fetch
        .send(Method::Json, &format!("{origin}{PATH}"), body.as_bytes())
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    read_reply(answer.clone())?;
    serde_json::from_str::<Availability>(&answer.body)
        .map(|v| v.available)
        .map_err(|_| WriteError::Refused("Yard returned an invalid availability".into()))
}
