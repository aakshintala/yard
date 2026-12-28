//! Milestones and their order (`docs/design/console-api.md`, Amendment 25,
//! as DECISION-C77-2 gives it; `docs/design/order.md`, section 3). Each
//! repo's milestones are rows of `milestones` ranked 1 to the count; a name a
//! ticket holds for the first time is created ranked last (a trigger on
//! `tickets`), and `yard milestone rank` moves one.
//!
//! Holds: Each repo's milestones and their rank, `yard milestone rank` and
//! `list`, the series-word `area:` label of migration
//! `202612112000_milestones`, the config list read once.
//!
//! Edit it for: The milestone order.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::tickets::{Milestones, bad_why};
use super::{Store, StoreError};

/// The event `yard milestone rank` appends when it moves a milestone
/// (console-api.md, "Milestones"): `{repo, name, from, to, by, why}`. It names
/// no ticket, so it is kept in `milestone_events`, not `events`.
pub const MILESTONE_RANKED: &str = "milestone.ranked";

/// One line of `yard milestone list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MilestoneRow {
    pub repo: String,
    pub name: String,
    pub rank: i64,
    pub open: i64,
    pub done: i64,
}

impl MilestoneRow {
    /// No ticket of it is open. Worked out from the tickets, never stored.
    pub fn finished(&self) -> bool {
        self.open == 0
    }
}

/// A move `yard milestone rank` made: `milestone.ranked`'s payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ranked {
    pub repo: String,
    pub name: String,
    pub from: i64,
    pub to: i64,
    pub by: String,
    pub why: String,
}

/// The `area:` label a title's series word gives (DECISION-C77-2, item 4):
/// the text before the title's first colon, when its last token holds a
/// digit. The label is the words before that token, lowercased and joined
/// by hyphens; when the token is the only one, its letters. `None` for a
/// title with no series word.
pub fn series_label(title: &str) -> Option<String> {
    let (head, _) = title.split_once(':')?;
    let tokens: Vec<&str> = head.split_whitespace().collect();
    let (last, words) = tokens.split_last()?;
    if !last.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let word = match words {
        [] => last
            .chars()
            .filter(|c| c.is_alphabetic())
            .collect::<String>(),
        words => words.join("-"),
    }
    .to_lowercase();
    (!word.is_empty()).then(|| format!("area:{word}"))
}

impl Store {
    /// Each repo's milestone names in rank order: what the ready list's
    /// milestone key reads.
    pub fn milestone_order(&self) -> Result<Milestones, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT repo, name FROM milestones ORDER BY repo, rank")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut order = Milestones::new();
        for row in rows {
            let (repo, name): (String, String) = row?;
            order.entry(repo).or_default().push(name);
        }
        Ok(order)
    }

    /// Milestone ranks without the ticket counts used by the milestone listing.
    pub fn milestone_ranks(&self) -> Result<Vec<(String, String, i64)>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT repo, name, rank FROM milestones ORDER BY repo, rank")?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Every milestone in order, of `repo` when given: by repo, then rank,
    /// with its open and done ticket counts.
    pub fn milestone_list(&self, repo: Option<&str>) -> Result<Vec<MilestoneRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT m.repo, m.name, m.rank,
                    (SELECT COUNT(*) FROM tickets t
                     WHERE t.repo = m.repo AND t.milestone = m.name AND t.state = 'open'),
                    (SELECT COUNT(*) FROM tickets t
                     WHERE t.repo = m.repo AND t.milestone = m.name AND t.state = 'closed')
             FROM milestones m
             WHERE ?1 IS NULL OR m.repo = ?1
             ORDER BY m.repo, m.rank",
        )?;
        let rows = statement
            .query_map([repo], |row| {
                Ok(MilestoneRow {
                    repo: row.get(0)?,
                    name: row.get(1)?,
                    rank: row.get(2)?,
                    open: row.get(3)?,
                    done: row.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Read `[repos."<owner>/<name>"] milestones` once: while the migration's
    /// mark is there, each repo's listed names are ranked first, in list
    /// order, and its other milestones after them in the order they had.
    /// Then the mark goes, and the list is never read again.
    pub fn seed_milestones(&self, lists: &Milestones) -> Result<(), StoreError> {
        // A read first: opening the store must not take the write lock once
        // the list has been read.
        if !self.milestones_pending()? {
            return Ok(());
        }
        self.seed_milestones_locked(lists)
    }

    /// Whether the migration's mark is still there.
    fn milestones_pending(&self) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT pending FROM milestones_config_pending", [], |row| {
                row.get::<_, i64>(0)
            })
            .optional()?
            .is_some())
    }

    /// The write half of [`Self::seed_milestones`], after the mark was read.
    fn seed_milestones_locked(&self, lists: &Milestones) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        // Another open may have read the list while this one waited for the
        // lock, and a `yard milestone rank` since then must not be undone.
        if !self.milestones_pending()? {
            return Ok(());
        }
        let order = self.milestone_order()?;
        for (repo, listed) in lists.iter().filter(|(_, listed)| !listed.is_empty()) {
            let mut names: Vec<&String> = Vec::new();
            for name in listed.iter().chain(order.get(repo).into_iter().flatten()) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            tx.execute("DELETE FROM milestones WHERE repo = ?1", [repo])?;
            for (at, name) in names.iter().enumerate() {
                tx.execute(
                    "INSERT INTO milestones (repo, name, rank) VALUES (?1, ?2, ?3)",
                    params![repo, name, at as i64 + 1],
                )?;
            }
        }
        tx.execute("DELETE FROM milestones_config_pending", [])?;
        tx.commit()?;
        Ok(())
    }

    /// Move milestone `name` to place `to`, counted from 1, shifting those
    /// between by one, and append `milestone.ranked`, in one transaction. A
    /// place past the end is the end. `repo` is needed only when more than
    /// one repo has a milestone of that name. Refused: a lane, a blank or
    /// bad `why`, a place of 0, an unknown name, and a name two repos share
    /// with no `repo`.
    pub fn rank_milestone(
        &self,
        repo: Option<&str>,
        name: &str,
        to: i64,
        by: &str,
        why: &str,
    ) -> Result<Ranked, StoreError> {
        let refuse = |why: String| Err(StoreError::Milestone(why));
        if by.starts_with("lane:") {
            return refuse(format!("{by} may not rank a milestone"));
        }
        if let Some(reason) = bad_why(why) {
            return refuse(reason);
        }
        let why = why.trim();
        if why.is_empty() {
            return refuse("say why the order changes, with --why".to_string());
        }
        if to < 1 {
            return refuse(format!("place {to} is not a place: places count from 1"));
        }
        let tx = self.transaction()?;
        let repos: Vec<String> = {
            let mut statement = tx.prepare(
                "SELECT repo FROM milestones WHERE name = ?1 AND (?2 IS NULL OR repo = ?2)
                 ORDER BY repo",
            )?;
            statement
                .query_map(params![name, repo], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        let repo = match repos.as_slice() {
            [] => {
                let place = repo.map_or(String::new(), |repo| format!(" in {repo}"));
                return refuse(format!(
                    "no milestone {name:?}{place}: `yard milestone list` names them"
                ));
            }
            [repo] => repo.clone(),
            several => {
                return refuse(format!(
                    "milestone {name:?} is in {}: name one with --repo",
                    several.join(", ")
                ));
            }
        };
        let (from, count): (i64, i64) = tx.query_row(
            "SELECT rank, (SELECT COUNT(*) FROM milestones WHERE repo = ?1)
             FROM milestones WHERE repo = ?1 AND name = ?2",
            params![repo, name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let to = to.min(count);
        if to < from {
            tx.execute(
                "UPDATE milestones SET rank = rank + 1 WHERE repo = ?1 AND rank >= ?2 AND rank < ?3",
                params![repo, to, from],
            )?;
        } else if to > from {
            tx.execute(
                "UPDATE milestones SET rank = rank - 1 WHERE repo = ?1 AND rank > ?2 AND rank <= ?3",
                params![repo, from, to],
            )?;
        }
        tx.execute(
            "UPDATE milestones SET rank = ?3 WHERE repo = ?1 AND name = ?2",
            params![repo, name, to],
        )?;
        let ranked = Ranked {
            repo,
            name: name.to_string(),
            from,
            to,
            by: by.to_string(),
            why: why.to_string(),
        };
        tx.execute(
            "INSERT INTO milestone_events (name, payload, at) VALUES (?1, ?2, ?3)",
            params![
                MILESTONE_RANKED,
                serde_json::to_string(&ranked)?,
                self.now().0
            ],
        )?;
        tx.commit()?;
        Ok(ranked)
    }

    /// Every `milestone.ranked` payload, oldest first.
    pub fn milestone_events(&self) -> Result<Vec<serde_json::Value>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT payload FROM milestone_events ORDER BY id")?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows.iter()
            .map(|text| Ok(serde_json::from_str(text)?))
            .collect()
    }
}

#[cfg(test)]
mod tests;
