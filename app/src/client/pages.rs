//! `GET /api/pages` and `GET /api/pages/{name}`: the live pages roles keep
//! (`yard/docs/design/console-api/read-pages.md`).

use std::collections::BTreeMap;

use serde::Deserialize;

use super::page::{self, Page};
use super::{Fetch, ReadError};

/// Every page, by name.
pub(crate) fn list(fetch: &dyn Fetch, origin: &str) -> Result<List, ReadError> {
    super::read(fetch, &format!("{origin}/api/pages"))
}

/// One page with its latest figures; `None` when no page has that name, or pages are off.
/// Reading it is what has `yardd` fill it.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str, name: &str) -> Result<Option<Live>, ReadError> {
    let url = format!("{origin}/api/pages/{name}");
    let answer = fetch.get(&url).map_err(|_| ReadError::NoAnswer)?;
    if answer.status == 404 {
        return Ok(None);
    }
    let body: Body = super::read_with(Ok(answer), &url)?;
    let filled_at = body.page.as_ref().and_then(|p| p["filled_at"].as_i64());
    Ok(Some(Live {
        page: body
            .page
            .map(|p| page::check(p.to_string().as_bytes()))
            .transpose(),
        filled_at,
        role: body.role,
        revision: body.revision,
        role_configured: body.role_configured,
        filling: body.filling,
        refresh_secs: body.refresh_secs,
        failure: body.failure,
        failures: body.failures,
    }))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct List {
    pub(crate) on: bool,
    pub(crate) pages: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Row {
    pub(crate) name: String,
    pub(crate) role: String,
    pub(crate) role_configured: bool,
}

#[derive(Deserialize)]
struct Body {
    role: String,
    revision: u64,
    role_configured: bool,
    page: Option<serde_json::Value>,
    filling: bool,
    refresh_secs: u64,
    failure: Option<String>,
    failures: BTreeMap<String, Failure>,
}

/// One read of a page.
#[derive(Debug, Clone)]
pub(crate) struct Live {
    pub(crate) role: String,
    pub(crate) revision: u64,
    pub(crate) role_configured: bool,
    /// The filled page, or why the app cannot draw it; `None` when `yardd` holds no figures.
    pub(crate) page: Result<Option<Page>, String>,
    pub(crate) filled_at: Option<i64>,
    /// A fill runs now: the next read has its figures.
    pub(crate) filling: bool,
    /// Seconds until a read may start the next fill.
    pub(crate) refresh_secs: u64,
    /// Why the last fill gave no page.
    pub(crate) failure: Option<String>,
    /// The parts the last fill failed, by their path in the page, as `parts[1]`.
    pub(crate) failures: BTreeMap<String, Failure>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Failure {
    pub(crate) error: String,
    /// When the figures still shown were read; `None` when the part has none.
    pub(crate) figures_at: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    #[test]
    fn reads_the_consoles_pages_and_tells_a_missing_one_from_a_failed_read() {
        let fake = Fake::console();
        let list = list(&fake, ORIGIN).unwrap();
        assert!(list.on);
        assert_eq!(
            list.pages
                .iter()
                .map(|p| (p.name.as_str(), p.role_configured))
                .collect::<Vec<_>>(),
            [("cost", true), ("old-counts", false)]
        );
        let cost = get(&fake, ORIGIN, "cost").unwrap().unwrap();
        assert_eq!(cost.page.unwrap().unwrap().title, "Tickets now");
        assert_eq!(cost.filled_at, Some(1796213400000));
        assert_eq!(cost.failures["parts[1]"].figures_at, Some(1796213100000));
        let old = get(&fake, ORIGIN, "old-counts").unwrap().unwrap();
        assert!(old.page.unwrap().is_none() && !old.role_configured);

        let gone = Fake::answering(404, "");
        assert!(get(&gone, ORIGIN, "cost").unwrap().is_none());
        let ill = Fake::answering(503, "");
        assert_eq!(get(&ill, ORIGIN, "cost").unwrap_err(), ReadError::NotYard);
    }
}
