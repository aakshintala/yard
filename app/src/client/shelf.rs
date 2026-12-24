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
pub struct Item {
    pub id: u64,
    /// `file`, `ticket` or `link`.
    pub kind: String,
    /// The file's id, the ticket's id or the link's address.
    #[serde(rename = "ref")]
    pub reference: String,
    pub title: String,
    pub by: String,
    pub at: i64,
    /// The root of the thread it came from; none for one put from a ticket's page.
    #[serde(default)]
    pub topic: Option<u64>,
    #[serde(default)]
    pub pinned_by: Option<String>,
    #[serde(default)]
    pub pinned_at: Option<i64>,
    /// A ticket item's state, as `GET /api/tickets` gives it.
    #[serde(default)]
    pub state: Option<String>,
    /// A running ticket item's lane.
    #[serde(default)]
    pub lane: Option<String>,
    /// File metadata is absent on older servers.
    #[serde(default)]
    pub file: Option<File>,
}

/// Metadata for a file on the shelf; its id is the item's reference.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct File {
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub removed: bool,
    pub missing: bool,
}

impl Item {
    pub fn file(&self) -> Option<super::files::File> {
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

    pub fn title(&self) -> String {
        match self.file.as_ref() {
            Some(f) if f.removed => format!("{} was removed", f.name),
            Some(f) if f.missing => format!("{} is missing", f.name),
            _ => self.title.clone(),
        }
    }
}

/// A channel's shelf in its three sections, each in the console's order.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Shelf {
    #[serde(default)]
    pub pinned: Vec<Item>,
    #[serde(default)]
    pub tickets: Vec<Item>,
    #[serde(default)]
    pub items: Vec<Item>,
}

/// Whose shelf it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Of {
    Channel(Channel),
    /// The Direct shelf of the role with this id.
    Direct(String),
}

/// A shelf a ticket is on: its channel's slug or its Direct shelf's role, neither for General,
/// and its name.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Shelved {
    #[serde(default)]
    pub work: Option<String>,
    /// Absent on older servers.
    #[serde(default)]
    pub direct: Option<String>,
    pub title: String,
}

/// What is put on a shelf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Put {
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
pub fn get(fetch: &dyn Fetch, origin: &str, of: &Of) -> Result<Shelf, ReadError> {
    super::read(fetch, &path(origin, of))
}

/// `POST` `what` onto the shelf.
pub fn put(fetch: &dyn Fetch, origin: &str, of: &Of, what: &Put) -> Result<Written, WriteError> {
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
pub fn pin(fetch: &dyn Fetch, origin: &str, id: u64, pinned: bool) -> Result<Written, WriteError> {
    picture::write(
        fetch,
        Method::Json,
        &format!("{origin}/api/shelf/{id}/pin"),
        json!({ "pinned": pinned }).to_string().as_bytes(),
    )
}

/// `DELETE /api/shelf/{id}`.
pub fn remove(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<Written, WriteError> {
    picture::write(
        fetch,
        Method::Delete,
        &format!("{origin}/api/shelf/{id}"),
        &[],
    )
}
