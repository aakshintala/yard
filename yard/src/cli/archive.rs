//! `yard archive`: search and read the closed issues and comments the
//! import archived (`docs/design/move.md`, section 3). Read-only.

use clap::Subcommand;
use serde::{Deserialize, Serialize};

use super::{CliError, Output};
use crate::store::Store;
use crate::types::IssueNumber;

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveCommand {
    /// The archived issues and comments that hold every word given, best
    /// first: issue number, title, a snippet and the URL.
    Search {
        /// The words; each is matched as written, `D-12-3` included.
        #[arg(required = true)]
        words: Vec<String>,
        /// Only this repo, `owner/name`.
        #[arg(long)]
        repo: Option<String>,
        /// Skip this many matches: a search shows 50 at a time, and says
        /// when more remain.
        #[arg(long, default_value_t = 0)]
        skip: usize,
    },
    /// An archived issue and its comments.
    Show {
        /// `owner/name#n`.
        issue: String,
    },
}

/// `owner/name#n` as the repo and the issue.
fn parse_issue(text: &str) -> Result<(&str, IssueNumber), CliError> {
    let usage = || CliError::Usage(format!("{text:?}: give the issue as owner/name#n"));
    let (repo, number) = text.rsplit_once('#').ok_or_else(usage)?;
    let number: i64 = number.parse().map_err(|_| usage())?;
    if !repo.contains('/') || number <= 0 {
        return Err(usage());
    }
    Ok((repo, IssueNumber(number)))
}

pub(super) fn archive_command(command: &ArchiveCommand, store: &Store) -> Result<Output, CliError> {
    match command {
        ArchiveCommand::Search { words, repo, skip } => {
            let page = store.archive_search(&words.join(" "), repo.as_deref(), *skip)?;
            let mut text = match page.hits.is_empty() {
                true => "nothing found".to_string(),
                false => page
                    .hits
                    .iter()
                    .map(|hit| {
                        format!(
                            "{}#{} {}\n  {}\n  {}",
                            hit.repo,
                            hit.issue,
                            hit.title,
                            hit.snippet.replace('\n', " "),
                            hit.url
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            if page.more {
                text += &format!(
                    "\nmore matches: repeat with --skip {}",
                    skip + page.hits.len()
                );
            }
            Output::new(page, text)
        }
        ArchiveCommand::Show { issue } => {
            let (repo, number) = parse_issue(issue)?;
            let rows = store.archived_issue(repo, number)?;
            let Some(first) = rows.first() else {
                return Err(CliError::Usage(format!("{issue}: nothing archived")));
            };
            let mut text = format!("{repo}#{number} {}\n", first.title);
            for row in &rows {
                let what = match row.comment {
                    true => "comment",
                    false => "issue",
                };
                text += &format!("\n{what} by {} ({})\n{}\n", row.author, row.url, row.body);
            }
            Output::new(rows, text.trim_end().to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_issue_is_named_owner_name_hash_number() {
        let (repo, number) = parse_issue("example/widgets#12").unwrap();
        assert_eq!((repo, number), ("example/widgets", IssueNumber(12)));
        for bad in ["example/widgets", "widgets#1", "example/widgets#x", "a/b#0"] {
            assert!(parse_issue(bad).is_err(), "{bad}");
        }
    }
}
