//! `yard shelf`: read a channel's or a role's Direct shelf and put, pin,
//! unpin or remove its items (`docs/design/console-api.md`, The channel's shelf, Contract). The
//! rows are `crate::store::shelf`'s; `ls` reads the sections the console
//! reads.
//!
//! Edit it for: `yard shelf ls`, `put`, `pin`, `unpin` and `rm`.

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{CliError, Output, escape, named};
use crate::config::Config;
use crate::service::console::shelf;
use crate::store::{ShelfPlace, ShelfPut, Store, StoreError};

/// `--direct <role>` on `ls` and `put`, where it names a shelf; `yard
/// --direct shelf ...`, before the subcommand, still opens the database.
#[derive(Debug, Clone, Default, Args, Serialize, Deserialize)]
pub struct DirectShelf {
    /// A role's Direct shelf, by the role's name.
    #[arg(id = "shelf_direct", long = "direct", value_name = "ROLE")]
    pub(crate) role: Option<String>,
    /// Takes the global `--direct`'s id, so clap does not add that flag here
    /// under the same name, and still hands this command its value.
    #[arg(id = "direct", long = "open-database", hide = true)]
    #[serde(skip)]
    open_database: bool,
}

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShelfCommand {
    /// Print a channel's or a Direct shelf: Pinned, then Tickets, then From threads,
    /// one item a line with its id.
    Ls {
        /// The channel or piece of work, by slug.
        #[arg(
            required_unless_present_any = ["general", "shelf_direct"],
            conflicts_with_all = ["general", "shelf_direct"]
        )]
        work: Option<String>,
        /// General's shelf.
        #[arg(long, conflicts_with = "shelf_direct")]
        #[serde(default)]
        general: bool,
        #[command(flatten)]
        #[serde(default)]
        direct: DirectShelf,
    },
    /// Put a ticket, or a link with its title, on a channel's or a Direct
    /// shelf.
    Put {
        /// The channel or piece of work, by slug.
        #[arg(
            required_unless_present_any = ["general", "shelf_direct"],
            conflicts_with_all = ["general", "shelf_direct"]
        )]
        work: Option<String>,
        /// General's shelf.
        #[arg(long, conflicts_with = "shelf_direct")]
        #[serde(default)]
        general: bool,
        #[command(flatten)]
        #[serde(default)]
        direct: DirectShelf,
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
    pub(crate) fn by_mut(&mut self) -> Option<&mut Option<String>> {
        match self {
            Self::Ls { .. } => None,
            Self::Put { by, .. }
            | Self::Pin { by, .. }
            | Self::Unpin { by, .. }
            | Self::Rm { by, .. } => Some(by),
        }
    }

    /// The name the command claims with `--by`.
    pub(crate) fn claimed(&self) -> Option<&str> {
        match self {
            Self::Ls { .. } => None,
            Self::Put { by, .. }
            | Self::Pin { by, .. }
            | Self::Unpin { by, .. }
            | Self::Rm { by, .. } => by.as_deref(),
        }
    }
}

/// The shelf `work`, `general` or `direct` names: the socket skips clap's
/// `required_unless_present_any` and `conflicts_with_all`, so check it here.
fn place<'a>(
    work: &'a Option<String>,
    general: bool,
    direct: &'a DirectShelf,
) -> Result<ShelfPlace<'a>, CliError> {
    match (work, general, &direct.role) {
        (Some(work), false, None) => Ok(ShelfPlace::Work(work)),
        (None, true, None) => Ok(ShelfPlace::General),
        (None, false, Some(role)) => Ok(ShelfPlace::Direct(role)),
        _ => Err(CliError::Usage(
            "name one of a channel's slug, --general or --direct <role>".to_string(),
        )),
    }
}

pub(super) fn shelf_command(
    command: &ShelfCommand,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    match command {
        ShelfCommand::Ls {
            work,
            general,
            direct,
        } => {
            let read = match place(work, *general, direct)? {
                ShelfPlace::Direct(role) => shelf::direct(store, &config.role_names(), role)?
                    .ok_or_else(|| StoreError::Shelf {
                        code: "role",
                        reason: format!("no role is named {role}"),
                    })?,
                ShelfPlace::General => shelf::channel(store, None)?.unwrap_or_default(),
                ShelfPlace::Work(slug) => {
                    shelf::channel(store, Some(slug))?.ok_or_else(|| StoreError::Shelf {
                        code: "work",
                        reason: format!("no channel or piece of work has slug {slug}"),
                    })?
                }
            };
            let text = ls_text(&read);
            Output::new(read, text)
        }
        ShelfCommand::Put {
            work,
            general,
            direct,
            ticket,
            url,
            title,
            by,
        } => {
            let place = place(work, *general, direct)?;
            let name = match place {
                ShelfPlace::General => "General's shelf".to_string(),
                ShelfPlace::Work(slug) => format!("{slug}'s shelf"),
                ShelfPlace::Direct(role) => {
                    shelf::configured(&config.role_names(), role)?;
                    format!("the Direct shelf of {role}")
                }
            };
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
            let item = store.put_on_shelf(place, &put, named(by)?)?;
            let text = format!("{} {} is on {name}", item.id, item.reference);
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
