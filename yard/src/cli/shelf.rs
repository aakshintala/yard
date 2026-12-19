//! `yard shelf`: read a channel's shelf and put, pin, unpin or remove its
//! items (`docs/design/console-api.md`, The channel's shelf, Contract). The
//! rows are `crate::store::shelf`'s; `ls` reads the sections the console
//! reads.
//!
//! Edit it for: `yard shelf ls`, `put`, `pin`, `unpin` and `rm`.

use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{CliError, Output, escape, named};
use crate::service::console::shelf;
use crate::store::{ShelfPut, Store, StoreError};

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShelfCommand {
    /// Print a channel's shelf: Pinned, then Tickets, then From threads,
    /// one item a line with its id.
    Ls {
        /// The channel or piece of work, by slug.
        #[arg(required_unless_present = "general", conflicts_with = "general")]
        work: Option<String>,
        /// General's shelf.
        #[arg(long)]
        #[serde(default)]
        general: bool,
    },
    /// Put a ticket, or a link with its title, on a channel's shelf.
    Put {
        /// The channel or piece of work, by slug.
        #[arg(required_unless_present = "general", conflicts_with = "general")]
        work: Option<String>,
        /// General's shelf.
        #[arg(long)]
        #[serde(default)]
        general: bool,
        /// The ticket, `t-<n>`.
        #[arg(long, required_unless_present = "url", conflicts_with_all = ["url", "title"])]
        ticket: Option<String>,
        /// An http or https URL.
        #[arg(long, requires = "title")]
        url: Option<String>,
        /// The link's title.
        #[arg(long)]
        title: Option<String>,
        /// Who puts it. Checked against the caller's token. Default: the
        /// caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Pin an item. Pinning a pinned item keeps its first pin.
    Pin {
        /// The item's id, as `ls` prints it.
        id: i64,
        /// Who pins it. Checked against the caller's token. Default: the
        /// caller.
        #[arg(long)]
        by: Option<String>,
    },
    /// Unpin an item. Unpinning an unpinned item changes nothing.
    Unpin {
        /// The item's id, as `ls` prints it.
        id: i64,
        #[arg(long)]
        by: Option<String>,
    },
    /// Take an item off its shelf. A file stays on its post.
    Rm {
        /// The item's id, as `ls` prints it.
        id: i64,
        #[arg(long)]
        by: Option<String>,
    },
}

impl ShelfCommand {
    /// The `by` the command's record carries, for `set_by` and the check
    /// against the caller's token.
    pub fn by_mut(&mut self) -> Option<&mut Option<String>> {
        match self {
            Self::Ls { .. } => None,
            Self::Put { by, .. }
            | Self::Pin { by, .. }
            | Self::Unpin { by, .. }
            | Self::Rm { by, .. } => Some(by),
        }
    }

    /// The name the command claims with `--by`.
    pub fn claimed(&self) -> Option<&str> {
        match self {
            Self::Ls { .. } => None,
            Self::Put { by, .. }
            | Self::Pin { by, .. }
            | Self::Unpin { by, .. }
            | Self::Rm { by, .. } => by.as_deref(),
        }
    }
}

/// The shelf `work` or `general` names: the socket skips clap's
/// `required_unless_present` and `conflicts_with`, so check it here.
fn channel(work: &Option<String>, general: bool) -> Result<Option<&str>, CliError> {
    match (work, general) {
        (Some(work), false) => Ok(Some(work)),
        (None, true) => Ok(None),
        _ => Err(CliError::Usage(
            "name a channel's slug or give --general, not both".to_string(),
        )),
    }
}

pub(super) fn shelf_command(command: &ShelfCommand, store: &Store) -> Result<Output, CliError> {
    match command {
        ShelfCommand::Ls { work, general } => {
            let work = channel(work, *general)?;
            let Some(read) = shelf::channel(store, work)? else {
                let slug = work.unwrap_or_default();
                return Err(StoreError::Shelf {
                    code: "work",
                    reason: format!("no channel or piece of work has slug {slug}"),
                }
                .into());
            };
            let text = ls_text(&read);
            Output::new(read, text)
        }
        ShelfCommand::Put {
            work,
            general,
            ticket,
            url,
            title,
            by,
        } => {
            let work = channel(work, *general)?;
            let put = match (ticket, url, title) {
                (Some(ticket), None, None) => ShelfPut::Ticket(ticket.clone()),
                (None, Some(url), Some(title)) => ShelfPut::Link {
                    url: url.clone(),
                    title: title.clone(),
                },
                _ => {
                    return Err(CliError::Usage(
                        "give --ticket <id>, or --url <url> with --title <title>".to_string(),
                    ));
                }
            };
            let item = store.put_on_shelf(work, &put, named(by)?)?;
            let text = format!(
                "{} {} is on {}'s shelf",
                item.id,
                item.reference,
                work.unwrap_or("General")
            );
            Output::new(shelf::item_json(store, &item)?, text)
        }
        ShelfCommand::Pin { id, by } | ShelfCommand::Unpin { id, by } => {
            let pinned = matches!(command, ShelfCommand::Pin { .. });
            let item = store.pin_shelf_item(*id, pinned, named(by)?)?;
            let text = match &item.pinned_by {
                Some(who) => format!("{} is pinned by {who}", item.id),
                None => format!("{} is not pinned", item.id),
            };
            Output::new(shelf::item_json(store, &item)?, text)
        }
        ShelfCommand::Rm { id, .. } => {
            let item = store.remove_shelf_item(*id)?;
            let text = format!("{} {} is off the shelf", item.id, item.reference);
            Output::new(shelf::item_json(store, &item)?, text)
        }
    }
}

/// `ls`'s lines: each non-empty section under its name, an item a line:
/// id, kind, ref, title, who added it, its pin, and a ticket's state.
fn ls_text(read: &Value) -> String {
    let mut lines = Vec::new();
    for (key, name) in [
        ("pinned", "Pinned"),
        ("tickets", "Tickets"),
        ("items", "From threads"),
    ] {
        let items = read[key].as_array().map(Vec::as_slice).unwrap_or_default();
        if items.is_empty() {
            continue;
        }
        lines.push(name.to_string());
        for item in items {
            let text = |field: &str| item[field].as_str().unwrap_or_default().to_string();
            let mut line = format!(
                "  {} {} {} {} (by {})",
                item["id"],
                text("kind"),
                text("ref"),
                escape(&text("title")),
                text("by")
            );
            if let Some(state) = item["state"].as_str() {
                line.push_str(&format!(" [{state}]"));
            }
            if let Some(who) = item["pinned_by"].as_str() {
                line.push_str(&format!(" pinned by {who}"));
            }
            lines.push(line);
        }
    }
    if lines.is_empty() {
        lines.push("the shelf is empty".to_string());
    }
    lines.join("\n")
}
