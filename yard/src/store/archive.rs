//! The archive (`docs/design/move.md`, section 3): closed issues and every
//! comment of every issue, with SQLite's full-text index. Read-only once
//! written and not a ticket: no ready list, brief or launch reads it.

use rusqlite::params;
use serde::Serialize;

use super::{Store, StoreError};
use crate::values::ids::IssueNumber;

/// One archived text: an issue's body, or one of its comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ArchiveRow {
    pub(crate) repo: String,
    pub(crate) issue: IssueNumber,
    /// A comment; else the issue's own body.
    pub(crate) comment: bool,
    /// The issue's title, on every row.
    pub(crate) title: String,
    /// `github:<login>`.
    pub(crate) author: String,
    pub(crate) body: String,
    pub(crate) url: String,
}

/// A search hit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ArchiveHit {
    pub(crate) repo: String,
    pub(crate) issue: IssueNumber,
    pub(crate) title: String,
    /// The matched text, each phrase found in `[` `]`.
    pub(crate) snippet: String,
    pub(crate) url: String,
}

/// The most hits a search returns at once; `skip` reads the rest.
pub(crate) const ARCHIVE_HITS: usize = 50;

/// One page of a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ArchivePage {
    pub(crate) hits: Vec<ArchiveHit>,
    /// Matches remain after this page: search again with a larger `skip`.
    pub(crate) more: bool,
}

/// `words` as an FTS5 query: each word a quoted phrase, all required. A
/// ruling id such as `D-12-3` is thus the tokens `d 12 3` side by side,
/// and no word is read as FTS5 syntax.
fn fts_query(words: &str) -> Option<String> {
    let phrases: Vec<String> = words
        .split_whitespace()
        .map(|word| format!("\"{}\"", word.replace('"', "\"\"")))
        .collect();
    (!phrases.is_empty()).then(|| phrases.join(" "))
}

impl Store {
    /// Archive `rows` in one transaction. A row whose URL is archived
    /// already is left as it is, so a second import writes nothing. Returns
    /// how many rows were new.
    pub(crate) fn archive(&self, rows: &[ArchiveRow]) -> Result<usize, StoreError> {
        Ok(self.archive_new(rows)?.len())
    }

    /// [`Store::archive`], returning the rows that were new.
    /// Joins the caller's transaction when there is one.
    pub(crate) fn archive_new(&self, rows: &[ArchiveRow]) -> Result<Vec<ArchiveRow>, StoreError> {
        let tx = self.join()?;
        let mut added = Vec::new();
        for row in rows {
            let inserted = self.conn.execute(
                "INSERT OR IGNORE INTO archive (repo, issue, comment, title, author, body, url)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    row.repo,
                    row.issue.0,
                    row.comment,
                    row.title,
                    row.author,
                    row.body,
                    row.url
                ],
            )?;
            if inserted > 0 {
                added.push(row.clone());
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(added)
    }

    /// The archived texts that hold every word of `words`, best first, after
    /// the first `skip`, at most [`ARCHIVE_HITS`], of `repo` alone when given.
    pub(crate) fn archive_search(
        &self,
        words: &str,
        repo: Option<&str>,
        skip: usize,
    ) -> Result<ArchivePage, StoreError> {
        let Some(query) = fts_query(words) else {
            return Ok(ArchivePage {
                hits: Vec::new(),
                more: false,
            });
        };
        let mut statement = self.conn.prepare(
            "SELECT archive.repo, archive.issue, archive.title,
                    snippet(archive_text, -1, '[', ']', '…', 16), archive.url
             FROM archive_text JOIN archive ON archive.id = archive_text.rowid
             WHERE archive_text MATCH ?1 AND (?2 IS NULL OR archive.repo = ?2)
             ORDER BY archive_text.rank, archive.id
             LIMIT ?3 OFFSET ?4",
        )?;
        // One more than a page, to know whether a next page exists.
        let mut hits: Vec<ArchiveHit> = statement
            .query_map(
                params![query, repo, ARCHIVE_HITS as i64 + 1, skip as i64],
                |row| {
                    Ok(ArchiveHit {
                        repo: row.get(0)?,
                        issue: IssueNumber(row.get(1)?),
                        title: row.get(2)?,
                        snippet: row.get(3)?,
                        url: row.get(4)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?;
        let more = hits.len() > ARCHIVE_HITS;
        hits.truncate(ARCHIVE_HITS);
        Ok(ArchivePage { hits, more })
    }

    /// Everything archived of one issue: its body, when archived, then its
    /// comments, oldest first.
    pub(crate) fn archived_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<Vec<ArchiveRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT repo, issue, comment, title, author, body, url FROM archive
             WHERE repo = ?1 AND issue = ?2 ORDER BY comment, id",
        )?;
        let rows = statement
            .query_map(params![repo, issue.0], |row| {
                Ok(ArchiveRow {
                    repo: row.get(0)?,
                    issue: IssueNumber(row.get(1)?),
                    comment: row.get(2)?,
                    title: row.get(3)?,
                    author: row.get(4)?,
                    body: row.get(5)?,
                    url: row.get(6)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    fn row(issue: i64, comment: bool, body: &str, url: &str) -> ArchiveRow {
        ArchiveRow {
            repo: "example/widgets".to_string(),
            issue: IssueNumber(issue),
            comment,
            title: format!("Issue {issue}"),
            author: "github:someone".to_string(),
            body: body.to_string(),
            url: url.to_string(),
        }
    }

    #[test]
    fn a_word_is_found_and_a_row_is_archived_once() {
        let (store, _) = store();
        let rows = [
            row(1, false, "The widget breaks.", "u/1"),
            row(1, true, "D-1-2 Use the \"other\" crate.", "u/1#c1"),
        ];
        assert_eq!(store.archive(&rows).unwrap(), 2);
        assert_eq!(store.archive(&rows).unwrap(), 0);
        let hits = store.archive_search("D-1-2", None, 0).unwrap().hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "u/1#c1");
        assert!(hits[0].snippet.contains("[D-1-2]"), "{}", hits[0].snippet);
        // FTS5 syntax in the words is read as words.
        assert!(
            store
                .archive_search("\"other\" OR", None, 0)
                .unwrap()
                .hits
                .is_empty()
        );
        assert_eq!(
            store
                .archive_search("\"other\"", None, 0)
                .unwrap()
                .hits
                .len(),
            1
        );
        assert!(store.archive_search("  ", None, 0).unwrap().hits.is_empty());
        assert!(
            store
                .archive_search("widget", Some("example/other"), 0)
                .unwrap()
                .hits
                .is_empty()
        );
        let shown = store
            .archived_issue("example/widgets", IssueNumber(1))
            .unwrap();
        assert_eq!(shown, rows);
    }

    /// More matches than a page are not dropped: the page says so, and
    /// `skip` reads the rest.
    #[test]
    fn matches_past_a_page_are_flagged_and_read_with_skip() {
        let (store, _) = store();
        let rows: Vec<ArchiveRow> = (1..=ARCHIVE_HITS as i64 + 5)
            .map(|n| row(n, true, "common word", &format!("u/{n}")))
            .collect();
        store.archive(&rows).unwrap();
        let first = store.archive_search("common", None, 0).unwrap();
        assert_eq!(first.hits.len(), ARCHIVE_HITS);
        assert!(first.more);
        let rest = store.archive_search("common", None, ARCHIVE_HITS).unwrap();
        assert_eq!(rest.hits.len(), 5);
        assert!(!rest.more);
        let mut urls: Vec<&str> = first
            .hits
            .iter()
            .chain(&rest.hits)
            .map(|h| h.url.as_str())
            .collect();
        urls.sort();
        urls.dedup();
        assert_eq!(urls.len(), ARCHIVE_HITS + 5);
        let exact = store.archive_search("common", None, 5).unwrap();
        assert_eq!(exact.hits.len(), ARCHIVE_HITS);
        assert!(!exact.more);
    }
}
