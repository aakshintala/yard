//! A channel's or a role's Direct shelf (console-api.md, The channel's shelf, Contract): `GET
//! /api/works/{slug}/shelf`, `GET /api/general/shelf` and `GET /api/direct/{role}/shelf`; and its
//! writes, each a session write:
//! [`put`] (`POST` to the same path), [`pin`] (`POST /api/shelf/{id}/pin`) and [`remove`]
//! (`DELETE /api/shelf/{id}`). The item is also `shelf[]` on a thread, and [`Shelved`] is
//! `shelves[]` on a ticket.

use serde::Deserialize;
use serde_json::json;

use super::picture::{self, WriteError, Written};
use super::topics::{Channel, escape};
use super::{Fetch, Method, ReadError};

/// One item on a shelf: a file, a ticket or a link.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Item {
    pub(crate) id: u64,
    /// `file`, `ticket` or `link`.
    pub(crate) kind: String,
    /// The file's id, the ticket's id or the link's address.
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) title: String,
    pub(crate) by: String,
    pub(crate) at: i64,
    /// The root of the thread it came from; none for one put from a ticket's page.
    #[serde(default)]
    pub(crate) topic: Option<u64>,
    #[serde(default)]
    pub(crate) pinned_by: Option<String>,
    #[serde(default)]
    pub(crate) pinned_at: Option<i64>,
    /// A ticket item's state, as `GET /api/tickets` gives it.
    #[serde(default)]
    pub(crate) state: Option<String>,
    /// A running ticket item's lane.
    #[serde(default)]
    pub(crate) lane: Option<String>,
    /// File metadata is absent on older servers.
    #[serde(default)]
    pub(crate) file: Option<File>,
}

/// Metadata for a file on the shelf; its id is the item's reference.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct File {
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) size: u64,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) removed: bool,
    pub(crate) missing: bool,
}

impl Item {
    pub(crate) fn file(&self) -> Option<super::files::File> {
        let file = self.file.as_ref()?;
        Some(super::files::File {
            id: self.reference.parse().ok()?,
            name: file.name.clone(),
            kind: file.kind.clone(),
            size: file.size,
            width: file.width,
            height: file.height,
            removed: file.removed,
            missing: file.missing,
        })
    }

    pub(crate) fn title(&self) -> String {
        match self.file.as_ref() {
            Some(f) if f.removed => format!("{} was removed", f.name),
            Some(f) if f.missing => format!("{} is missing", f.name),
            _ => self.title.clone(),
        }
    }
}

/// A channel's shelf in its three sections, each in the console's order.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub(crate) struct Shelf {
    #[serde(default)]
    pub(crate) pinned: Vec<Item>,
    #[serde(default)]
    pub(crate) tickets: Vec<Item>,
    #[serde(default)]
    pub(crate) items: Vec<Item>,
}

/// Whose shelf it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Of {
    Channel(Channel),
    /// The Direct shelf of the role with this id.
    Direct(String),
}

/// A shelf a ticket is on: its channel's slug or its Direct shelf's role, neither for General,
/// and its name.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Shelved {
    #[serde(default)]
    pub(crate) work: Option<String>,
    /// Absent on older servers.
    #[serde(default)]
    pub(crate) direct: Option<String>,
    pub(crate) title: String,
}

/// What is put on a shelf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Put {
    Ticket(String),
    Link { url: String, title: String },
}

/// The address on `origin` of the shelf of `of`.
fn path(origin: &str, of: &Of) -> String {
    match of {
        Of::Channel(Channel::General) => format!("{origin}/api/general/shelf"),
        Of::Channel(Channel::Work(slug)) => format!("{origin}/api/works/{}/shelf", escape(slug)),
        Of::Direct(role) => format!("{origin}/api/direct/{}/shelf", escape(role)),
    }
}

/// `GET` the shelf.
pub(crate) fn get(fetch: &dyn Fetch, origin: &str, of: &Of) -> Result<Shelf, ReadError> {
    super::read(fetch, &path(origin, of))
}

/// `POST` `what` onto the shelf.
pub(crate) fn put(
    fetch: &dyn Fetch,
    origin: &str,
    of: &Of,
    what: &Put,
) -> Result<Written, WriteError> {
    let body = match what {
        Put::Ticket(id) => json!({ "ticket": id }),
        Put::Link { url, title } => json!({ "url": url, "title": title }),
    };
    picture::write(
        fetch,
        Method::Json,
        &path(origin, of),
        body.to_string().as_bytes(),
    )
}

/// `POST /api/shelf/{id}/pin`: pins the item, or unpins it.
pub(crate) fn pin(
    fetch: &dyn Fetch,
    origin: &str,
    id: u64,
    pinned: bool,
) -> Result<Written, WriteError> {
    picture::write(
        fetch,
        Method::Json,
        &format!("{origin}/api/shelf/{id}/pin"),
        json!({ "pinned": pinned }).to_string().as_bytes(),
    )
}

/// `DELETE /api/shelf/{id}`.
pub(crate) fn remove(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<Written, WriteError> {
    picture::write(
        fetch,
        Method::Delete,
        &format!("{origin}/api/shelf/{id}"),
        &[],
    )
}
