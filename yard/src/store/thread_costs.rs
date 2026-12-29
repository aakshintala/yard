//! The cost report by owner thread (`docs/design/roles.md` section 6,
//! `yard activation cost --threads`): which thread each run belongs to, and
//! what the threads of a span cost.
//!
//! Holds: The read behind the view, from stored rows only.
//!
//! Edit it for: What ties a run to a thread, or what the view counts. Its
//! text is in `cli/thread_costs.rs`.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;
use serde::Serialize;

use super::{OWNER, Store, StoreError, Subject, SubjectKind, Wake};

/// The reasons a `thread_moved` record gives.
pub(crate) const MOVE_REASONS: [&str; 5] = [
    "asked",
    "corrected",
    "required",
    "repeated_error",
    "run_failed",
];

/// One role's owner threads whose first post falls in a span.
#[derive(Debug, Default, Serialize)]
pub(crate) struct ThreadCosts {
    pub(crate) role: String,
    /// `YYYY-MM-DD`, both ends included, in the owner's time zone.
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) threads: usize,
    /// What the threads cost together.
    pub(crate) cost_usd: f64,
    pub(crate) mean_cost_usd: Option<f64>,
    pub(crate) median_cost_usd: Option<f64>,
    pub(crate) cost_by_model: BTreeMap<String, f64>,
    pub(crate) started_cheaper: usize,
    pub(crate) moved: usize,
    /// `moved` over `threads`; none when there is no thread.
    pub(crate) moved_share: Option<f64>,
    pub(crate) moved_by_reason: BTreeMap<String, usize>,
    pub(crate) picked: usize,
    /// Keyed `<model>/<effort>`.
    pub(crate) picks: BTreeMap<String, usize>,
    /// The threads' runs that ended after `to`.
    pub(crate) later_runs: usize,
    /// The counted runs, tied or not, that recorded no cost.
    pub(crate) cost_missing: usize,
    pub(crate) not_tied: NotTied,
    pub(crate) rows: Vec<ThreadRow>,
}

/// The span's runs that are in no owner thread.
#[derive(Debug, Default, Serialize)]
pub(crate) struct NotTied {
    pub(crate) runs: usize,
    pub(crate) cost_usd: f64,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct ThreadRow {
    pub(crate) root: i64,
    /// The date of the thread's first post.
    pub(crate) day: String,
    /// Runs given this thread's posts, a shared run included.
    pub(crate) runs: usize,
    pub(crate) later_runs: usize,
    /// This thread's share of its runs' costs.
    pub(crate) cost_usd: f64,
    pub(crate) cost_missing: usize,
    pub(crate) started_cheaper: bool,
    /// The reason the role moved the thread up, when it did.
    pub(crate) moved: Option<String>,
    pub(crate) pick: Option<String>,
}

/// One ended run, or one job run outside any run.
struct Run {
    /// None for a job `yard job run` started outside any activation.
    id: Option<i64>,
    day: String,
    /// Its cost by model, its helper jobs' included.
    costs: Vec<(String, f64)>,
    missing: bool,
    cheaper: bool,
}

impl Store {
    /// The owner threads of `role` whose first post falls from `from` to
    /// `to`, each with the cost of all its runs so far, and the span's runs
    /// in no thread.
    pub(crate) fn thread_costs(
        &self,
        role: &str,
        from: &str,
        to: &str,
    ) -> Result<ThreadCosts, StoreError> {
        let mut report = ThreadCosts {
            role: role.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            moved_by_reason: MOVE_REASONS.map(|reason| (reason.to_string(), 0)).into(),
            ..ThreadCosts::default()
        };
        // Each thread met, by root; none when its first post is outside the
        // span.
        let mut threads: BTreeMap<i64, Option<ThreadRow>> = BTreeMap::new();
        // A thread of the span has no run that ended before the span.
        for run in self.runs_since(role, from)? {
            let mut roots = BTreeSet::new();
            if let Some(id) = run.id {
                for post in self.posts_given_to_run(id)? {
                    roots.extend(self.owner_thread_root(post)?);
                }
            }
            if roots.is_empty() {
                if run.day.as_str() <= to {
                    report.not_tied.runs += 1;
                    report.not_tied.cost_usd += run.costs.iter().map(|(_, c)| c).sum::<f64>();
                    report.cost_missing += usize::from(run.missing);
                }
                continue;
            }
            let shares = roots.len() as f64;
            let (mut counted, mut later) = (false, false);
            for root in roots {
                if let std::collections::btree_map::Entry::Vacant(entry) = threads.entry(root) {
                    let day = self.date_of(self.post(root)?.at);
                    let inside = day.as_str() >= from && day.as_str() <= to;
                    entry.insert(inside.then(|| ThreadRow {
                        root,
                        day,
                        started_cheaper: run.cheaper,
                        ..ThreadRow::default()
                    }));
                }
                let Some(Some(row)) = threads.get_mut(&root) else {
                    continue;
                };
                counted = true;
                row.runs += 1;
                if run.day.as_str() > to {
                    later = true;
                    row.later_runs += 1;
                }
                row.cost_missing += usize::from(run.missing);
                for (model, cost) in &run.costs {
                    row.cost_usd += cost / shares;
                    *report.cost_by_model.entry(model.clone()).or_default() += cost / shares;
                }
            }
            report.later_runs += usize::from(later);
            report.cost_missing += usize::from(counted && run.missing);
        }
        // A thread is counted from its first post, ended run or not.
        for (root, cheaper) in self.threads_without_an_ended_run(role)? {
            if let std::collections::btree_map::Entry::Vacant(entry) = threads.entry(root) {
                let day = self.date_of(self.post(root)?.at);
                let inside = day.as_str() >= from && day.as_str() <= to;
                entry.insert(inside.then(|| ThreadRow {
                    root,
                    day,
                    started_cheaper: cheaper,
                    ..ThreadRow::default()
                }));
            }
        }
        for mut row in threads.into_values().flatten() {
            row.moved = self.thread_move_reason(role, row.root)?;
            let (model, effort) = self.thread_pick(row.root)?;
            row.pick = (model != "auto" || effort != "auto").then(|| format!("{model}/{effort}"));
            report.cost_usd += row.cost_usd;
            report.started_cheaper += usize::from(row.started_cheaper);
            if let Some(reason) = &row.moved {
                report.moved += 1;
                *report.moved_by_reason.entry(reason.clone()).or_default() += 1;
            }
            if let Some(pick) = &row.pick {
                report.picked += 1;
                *report.picks.entry(pick.clone()).or_default() += 1;
            }
            report.rows.push(row);
        }
        report.threads = report.rows.len();
        let mut costs: Vec<f64> = report.rows.iter().map(|row| row.cost_usd).collect();
        costs.sort_by(f64::total_cmp);
        if !costs.is_empty() {
            let n = costs.len();
            report.mean_cost_usd = Some(report.cost_usd / n as f64);
            report.median_cost_usd = Some((costs[(n - 1) / 2] + costs[n / 2]) / 2.0);
            report.moved_share = Some(report.moved as f64 / n as f64);
        }
        Ok(report)
    }

    /// The owner threads opened to `role`, or with a run of it still queued
    /// or running, each with whether such a run started on a cheaper model.
    fn threads_without_an_ended_run(&self, role: &str) -> Result<Vec<(i64, bool)>, StoreError> {
        let mut posts: Vec<(i64, bool)> = Vec::new();
        let mut statement = self.conn.prepare(
            "SELECT id, coalesce(wake_model, 0) = 1 FROM activations
             WHERE role = ?1 AND state != 'ended' ORDER BY id",
        )?;
        let open = statement
            .query_map([role], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(i64, bool)>, _>>()?;
        for (id, cheaper) in open {
            let given = self.posts_given_to_run(id)?;
            posts.extend(given.into_iter().map(|post| (post, cheaper)));
        }
        let mut statement = self
            .conn
            .prepare("SELECT id FROM posts WHERE addressee = ?1 AND sender = ?2")?;
        let opened = statement.query_map(params![role, OWNER], |row| row.get(0))?;
        for post in opened {
            posts.push((post?, false));
        }
        let mut roots = Vec::new();
        for (post, cheaper) in posts {
            roots.extend(self.owner_thread_root(post)?.map(|root| (root, cheaper)));
        }
        Ok(roots)
    }

    /// `role`'s runs that ended on `from` or later, oldest first, then the
    /// jobs it ran outside any activation.
    fn runs_since(&self, role: &str, from: &str) -> Result<Vec<Run>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, zone_date(ended_at), cost_usd,
                    coalesce(cost_per_session, 0) = 1 AND resumed = 1, resumes,
                    coalesce(model, 'unknown'), coalesce(wake_model, 0) = 1
             FROM activations
             WHERE role = ?1 AND state = 'ended' AND zone_date(ended_at) >= ?2
             ORDER BY id",
        )?;
        let mut rows = statement.query(params![role, from])?;
        let mut runs = Vec::new();
        while let Some(row) = rows.next()? {
            let mut run = Run {
                id: Some(row.get(0)?),
                day: row.get(1)?,
                costs: Vec::new(),
                missing: false,
                cheaper: row.get(6)?,
            };
            match row.get::<_, Option<f64>>(2)? {
                Some(cost) => {
                    let earlier = match row.get(3)? {
                        true => self.last_recorded_cost(row.get(4)?)?,
                        false => 0.0,
                    };
                    run.costs.push((row.get(5)?, cost - earlier));
                }
                None => run.missing = true,
            }
            runs.push(run);
        }
        let mut statement = self.conn.prepare(
            "SELECT j.parent, coalesce(j.model, 'unknown'), j.cost_usd
             FROM jobs j JOIN activations a ON a.id = j.parent
             WHERE j.kind = 'helper' AND j.cost_usd IS NOT NULL AND a.role = ?1
               AND a.state = 'ended' AND zone_date(a.ended_at) >= ?2",
        )?;
        let mut rows = statement.query(params![role, from])?;
        while let Some(row) = rows.next()? {
            let parent: i64 = row.get(0)?;
            if let Ok(at) = runs.binary_search_by_key(&Some(parent), |run| run.id) {
                runs[at].costs.push((row.get(1)?, row.get(2)?));
            }
        }
        let mut statement = self.conn.prepare(
            "SELECT zone_date(ended_at), coalesce(model, 'unknown'), cost_usd FROM jobs
             WHERE kind = 'helper' AND parent IS NULL AND caller = ?1
               AND ended_at IS NOT NULL AND zone_date(ended_at) >= ?2",
        )?;
        let mut rows = statement.query(params![role, from])?;
        while let Some(row) = rows.next()? {
            let cost: Option<f64> = row.get(2)?;
            let model: String = row.get(1)?;
            runs.push(Run {
                id: None,
                day: row.get(0)?,
                missing: cost.is_none(),
                costs: cost.map(|cost| (model, cost)).into_iter().collect(),
                cheaper: false,
            });
        }
        Ok(runs)
    }

    /// The posts that woke run `id` or were sent to it: its subject's, the
    /// posts of its sweep, those sent while it ran, and the owner's messages
    /// its prompt gave.
    fn posts_given_to_run(&self, id: i64) -> Result<BTreeSet<i64>, StoreError> {
        let (kind, subject): (String, Option<String>) = self.conn.query_row(
            "SELECT subject_kind, subject_id FROM activations WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let written = match subject {
            Some(subject) => format!("{kind}:{subject}"),
            None => kind,
        };
        let subject = Subject::parse(&written)?;
        let mut posts = BTreeSet::new();
        let mut batch = None;
        match (subject.kind, subject.wake) {
            (SubjectKind::Topic | SubjectKind::Post, _) | (SubjectKind::Due, Some(Wake::Post)) => {
                posts.extend(subject.id);
            }
            (SubjectKind::Due, Some(Wake::Sweep)) => batch = subject.id,
            _ => {}
        }
        let mut statement = self.conn.prepare_cached(
            // A `held` message is answered before the further turn that
            // gives it: a run that did not end cleanly, or one on a cheaper
            // model handing it over, never took it.
            "SELECT CAST(substr(s.item, 3) AS INTEGER) FROM sends s
             JOIN activations a ON a.id = s.activation
             WHERE s.activation = ?1 AND s.item LIKE 'P-%'
               AND (s.state = 'sent' OR (s.state = 'held' AND s.hand_over = 0
                    AND a.end_reason IN ('settled', 'waiting', 'unsettled')))
             UNION SELECT post FROM run_posts WHERE activation = ?1
             UNION SELECT item FROM role_batch_members WHERE batch = ?2 AND kind = 'post'",
        )?;
        let given = statement.query_map(params![id, batch], |row| row.get::<_, i64>(0))?;
        for post in given {
            posts.insert(post?);
        }
        Ok(posts)
    }

    /// Why `role` moved the thread of `root` up, when it did.
    fn thread_move_reason(&self, role: &str, root: i64) -> Result<Option<String>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(
                "SELECT reason FROM thread_moves WHERE role = ?1 AND root = ?2",
                params![role, root],
                |row| row.get(0),
            )
            .optional()?)
    }
}
