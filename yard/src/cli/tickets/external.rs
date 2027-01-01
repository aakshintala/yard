//! `yard ticket hold --external`: the URLs it takes, and the GitHub read
//! made before a hold is written (move.md, section 3).
//!
//! Edit it for: parsing, refusing, reading and setting or clearing external
//! holds from the command line.

use super::{HoldArgs, held_until_reply, named_holds, running, show};
use crate::cli::{CliError, Output};
use crate::config::Config;
use crate::ports::github::{ExternalState, GitHub};
use crate::store::{NewExternalHold, Store, StoreError};
use crate::types::IssueNumber;

/// An issue or pull request a `--external` URL names.
pub(super) struct External {
    pub(super) repo: String,
    pub(super) number: IssueNumber,
    /// The URL with no `#...` or `?...`.
    pub(super) url: String,
}

impl External {
    pub(super) fn name(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }
}

pub(super) fn parse(url: &str) -> Result<External, CliError> {
    let bare = url.split(['#', '?']).next().unwrap_or_default();
    let named = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let parts: Vec<&str> = bare
        .strip_prefix("https://github.com/")
        .map(|path| path.split('/').collect())
        .unwrap_or_default();
    if let [owner, repo, "issues" | "pull", number] = parts[..]
        && named(owner)
        && named(repo)
        && number.bytes().all(|b| b.is_ascii_digit())
        && let Ok(number @ 1..) = number.parse()
    {
        return Ok(External {
            repo: format!("{owner}/{repo}"),
            number: IssueNumber(number),
            url: bare.to_string(),
        });
    }
    Err(CliError::Usage(format!(
        "\"{url}\" is not a GitHub issue or pull request: write \
         https://github.com/<owner>/<repo>/issues/<n> or \
         https://github.com/<owner>/<repo>/pull/<n>"
    )))
}

/// Set the holds `args` names, at least one of them external: every URL is
/// checked and read before anything is written, so a refusal writes nothing.
/// GitHub is read with the token of the ticket's own repo.
pub(crate) fn hold_external(
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    args: &HoldArgs,
) -> Result<Output, CliError> {
    let id = args.ticket;
    // Checked before GitHub is read: a refused reason reads nothing and writes nothing.
    Store::check_why(id, args.why.as_deref())?;
    let holds = named_holds(
        store,
        config,
        id,
        args.until.as_deref(),
        args.sighting,
        &args.issue,
        false,
    )?;
    let own = store.ticket(id)?.repo;
    let externals = args
        .external
        .iter()
        .map(|url| parse(url))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(mine) = externals
        .iter()
        .find(|external| external.repo.eq_ignore_ascii_case(&own))
    {
        return Err(CliError::Usage(format!(
            "{} is in {id}'s own repo: hold on it with --issue {}",
            mine.name(),
            mine.number
        )));
    }
    let taken = |error| match error {
        StoreError::AlreadyClaimed { holder, .. } => running(id, &holder),
        other => other.into(),
    };
    store.external_holdable(id).map_err(taken)?;
    let mut read = Vec::new();
    for external in externals {
        // Set again, it changes nothing, so nothing is read.
        if store.has_external_hold(id, &external.repo, external.number)? {
            continue;
        }
        let name = external.name();
        let found = github
            .external_issue(&own, &external.repo, external.number)
            .map_err(|error| {
                CliError::Usage(format!("cannot read {name}, so no hold is set: {error}"))
            })?;
        if found.state != ExternalState::Open {
            return Err(CliError::Usage(format!(
                "{name} is {} already, so no hold is set",
                found.state.word()
            )));
        }
        read.push(NewExternalHold {
            repo: external.repo,
            number: external.number,
            url: external.url,
            state: found.state,
            checked_at: store.now(),
            comment: found
                .newest_comment
                .map(|comment| (comment.created_at, comment.url)),
        });
    }
    store
        .hold_with_external(id, &holds, &read, args.why.as_deref())
        .map_err(taken)?;
    Ok(held_until_reply(
        store,
        id,
        args.until.as_deref(),
        show(store, id)?,
    ))
}
