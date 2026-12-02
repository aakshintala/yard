//! The `yard` command surface. Every command prints one JSON value.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};

use crate::ports::clock::SystemClock;
use crate::store::{NewTicket, Store, StoreError, TicketKind};
use crate::types::{IssueNumber, TicketId};

#[derive(Debug, Parser)]
#[command(
    name = "yard",
    version,
    about = "Tickets and the conductor that runs them"
)]
pub struct Cli {
    /// The store's database file.
    #[arg(long, env = "YARD_DB")]
    pub db: PathBuf,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create, show and list tickets.
    Ticket {
        #[command(subcommand)]
        command: TicketCommand,
    },
    /// Claim a ticket for a holder. Fails while a live claim exists.
    Claim {
        ticket: TicketId,
        /// Who is taking the ticket.
        #[arg(long)]
        holder: String,
        /// How long the claim lasts unless renewed, in seconds.
        #[arg(long)]
        lease_secs: u64,
    },
    /// Print a ticket's events, oldest first.
    Events { ticket: TicketId },
}

#[derive(Debug, Subcommand)]
pub enum TicketCommand {
    /// Create a ticket.
    New(NewArgs),
    /// Print one ticket and the open tickets that block it.
    Show { ticket: TicketId },
    /// Print every ticket.
    List,
    /// Print the ready list: open tickets with no open blocker and no live claim.
    Ready,
}

#[derive(Debug, Args)]
pub struct NewArgs {
    /// The repository the ticket's change lands in, as owner/name.
    #[arg(long)]
    pub repo: String,
    #[arg(long)]
    pub title: String,
    #[arg(long, default_value = "")]
    pub body: String,
    /// task, bug or sweep.
    #[arg(long, default_value = "task", value_parser = parse_kind)]
    pub kind: TicketKind,
    /// Never publish this ticket to GitHub.
    #[arg(long)]
    pub internal: bool,
    /// The ticket's GitHub issue, when it has one.
    #[arg(long)]
    pub github_issue: Option<i64>,
    /// A ticket that must close first. Repeat for several.
    #[arg(long = "blocked-by")]
    pub blocked_by: Vec<TicketId>,
}

fn parse_kind(text: &str) -> Result<TicketKind, serde_json::Error> {
    serde_json::from_value(Value::String(text.to_string()))
}

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

/// Open the store and run the command.
pub fn run(cli: &Cli) -> Result<Value, CliError> {
    let store = Store::open(&cli.db, Arc::new(SystemClock))?;
    execute(&cli.command, &store)
}

/// Run a command against an open store and return what it prints.
pub fn execute(command: &Command, store: &Store) -> Result<Value, CliError> {
    let value = match command {
        Command::Ticket { command } => match command {
            TicketCommand::New(new) => serde_json::to_value(store.new_ticket(&NewTicket {
                github_issue: new.github_issue.map(IssueNumber),
                repo: new.repo.clone(),
                title: new.title.clone(),
                body: new.body.clone(),
                kind: new.kind,
                internal: new.internal,
                blocked_by: new.blocked_by.clone(),
            })?)?,
            TicketCommand::Show { ticket } => {
                let mut value = serde_json::to_value(store.ticket(*ticket)?)?;
                value["blocked_by"] = json!(store.open_blockers(*ticket)?);
                value
            }
            TicketCommand::List => serde_json::to_value(store.list_tickets()?)?,
            TicketCommand::Ready => serde_json::to_value(store.ready_list()?)?,
        },
        Command::Claim {
            ticket,
            holder,
            lease_secs,
        } => {
            let lease = Duration::from_secs(*lease_secs);
            serde_json::to_value(store.claim(*ticket, holder, lease)?)?
        }
        Command::Events { ticket } => serde_json::to_value(store.events(*ticket)?)?,
    };
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::clock::fake::FakeClock;
    use crate::types::Timestamp;

    fn store() -> Store {
        Store::in_memory(Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap()
    }

    fn yard(store: &Store, args: &[&str]) -> Result<Value, CliError> {
        let args = ["yard", "--db", "unused.db"].iter().chain(args);
        execute(&Cli::try_parse_from(args).unwrap().command, store)
    }

    #[test]
    fn ticket_new_show_list_and_ready_print_tickets() {
        let store = store();
        let new = ["ticket", "new", "--repo", "example/widgets", "--title"];
        let first = yard(&store, &[&new[..], &["First"]].concat()).unwrap();
        assert_eq!(
            first,
            json!({
                "id": "t-1",
                "github_issue": null,
                "repo": "example/widgets",
                "title": "First",
                "body": "",
                "state": "open",
                "kind": "task",
                "internal": false,
                "created_at": 1_000,
            })
        );
        let options = [
            "Second",
            "--body",
            "Sweep the lot.",
            "--kind",
            "sweep",
            "--internal",
            "--github-issue",
            "12",
            "--blocked-by",
            "t-1",
        ];
        let second = yard(&store, &[&new[..], &options].concat()).unwrap();
        assert_eq!(second["kind"], "sweep");
        assert_eq!(second["internal"], true);
        assert_eq!(second["github_issue"], 12);

        let shown = yard(&store, &["ticket", "show", "t-2"]).unwrap();
        assert_eq!(shown["body"], "Sweep the lot.");
        assert_eq!(shown["blocked_by"], json!(["t-1"]));
        assert_eq!(
            yard(&store, &["ticket", "list"]).unwrap(),
            json!([first, second])
        );
        assert_eq!(yard(&store, &["ticket", "ready"]).unwrap(), json!([first]));
    }

    #[test]
    fn claim_prints_the_claim_and_takes_the_ticket_off_the_ready_list() {
        let store = store();
        let new = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "Work",
        ];
        yard(&store, &new).unwrap();
        let claim = ["claim", "t-1", "--holder", "lane-a", "--lease-secs", "60"];

        assert_eq!(
            yard(&store, &claim).unwrap(),
            json!({"ticket": "t-1", "holder": "lane-a", "claimed_at": 1_000, "expires_at": 61_000})
        );
        assert_eq!(yard(&store, &["ticket", "ready"]).unwrap(), json!([]));
        let error = yard(&store, &claim).unwrap_err();
        assert_eq!(
            error.to_string(),
            "ticket t-1 is claimed by lane-a until 61000"
        );
    }

    #[test]
    fn events_prints_a_tickets_record() {
        let store = store();
        let new = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "Work",
        ];
        yard(&store, &new).unwrap();
        store
            .append_event(TicketId(1), "push.done", &json!({"commit": "c1"}))
            .unwrap();
        assert_eq!(
            yard(&store, &["events", "t-1"]).unwrap(),
            json!([{
                "seq": 1,
                "ticket": "t-1",
                "name": "push.done",
                "payload": {"commit": "c1"},
                "at": 1_000,
            }])
        );
    }

    #[test]
    fn bad_arguments_are_refused_before_the_store_is_touched() {
        for args in [
            &["ticket", "show", "12"][..],
            &[
                "ticket", "new", "--repo", "r", "--title", "t", "--kind", "epic",
            ],
            &["claim", "t-1", "--holder", "lane-a"],
            &["post"],
        ] {
            let args = ["yard", "--db", "unused.db"].iter().chain(args);
            assert!(Cli::try_parse_from(args).is_err());
        }
    }
}
