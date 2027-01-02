//! Splitting a big ticket (pipeline.md, "Splitting a big ticket"): what a
//! questions job's `estimate` and `split` must hold at `yard job end`, the
//! slices yardd files for a split, and the record reads the size backstop
//! needs: whether a ticket is a slice and whether it was ruled whole. The
//! `split_lines` in force is worked out by the caller, in
//! `settings/opening.rs`; a job's end takes it only for the settings its own
//! transaction reads.

use serde_json::{Value, json};

use super::{Held, Moved, NewTicket, SettingRow, Store, StoreError};
use crate::values::ids::TicketId;
use crate::values::markdown::{intro, section};
use crate::values::runner::Slice;

/// The event a split records on its parent and on each slice.
pub const TICKET_SPLIT: &str = "ticket.split";
/// The event a ruling at a `too_big` park records: the ticket stays whole.
pub const TICKET_WHOLE: &str = "ticket.whole";
/// The heading a slice keeps its parent's problem under.
const PARENT_PROBLEM: &str = "The problem of the ticket this was split from";
/// How many slices a split may have.
pub const SLICES: std::ops::RangeInclusive<usize> = 2..=3;

/// What is wrong with a questions form's `estimate` and `split`, against the
/// repo's `split_lines`: a split needs 2 or 3 slices, each a non-blank
/// `title`, `body` and `leaves`, a body that opens with `## Problem` and
/// `## After this`, and only an estimate over `split_lines`
/// has one. Questions asked park first and split once answered; a completed
/// form (no questions) on a ticket no split filed must carry an `estimate`,
/// and over `split_lines` it must have a split.
/// A slice is never split again.
pub fn split_faults(form: &Value, split_lines: u32, slice: bool) -> Vec<String> {
    let estimate = form["estimate"].as_u64();
    let split = &form["split"];
    let given = !split.is_null() && split.as_array().is_none_or(|items| !items.is_empty());
    let over = estimate.is_some_and(|lines| lines > u64::from(split_lines));
    let asking = form["questions"]
        .as_array()
        .is_some_and(|asked| !asked.is_empty());
    let mut faults = Vec::new();
    // The event keeps the estimate as a u32: a count past it would be lost.
    if estimate.is_some_and(|lines| u32::try_from(lines).is_err()) {
        faults.push(format!("`estimate`: at most {} lines", u32::MAX));
    }
    if given {
        faults.extend(slice_faults(split));
        faults.extend(opening_faults(split));
        if asking {
            faults.push(
                "`split`: not with `questions`: ask them, and split once they are answered"
                    .to_string(),
            );
        }
        if slice {
            faults.push(
                "`split`: this ticket is a slice of a split; a slice is not split again"
                    .to_string(),
            );
        } else if !over {
            faults.push(format!(
                "`split`: only with an `estimate` over split_lines ({split_lines})"
            ));
        }
    } else if !slice && !asking && estimate.is_none() {
        faults.push(
            "`estimate`: required: the lines you expect the change to add plus delete".to_string(),
        );
    } else if over && !slice && !asking {
        faults.push(format!(
            "`split`: required: the estimate of {} lines is over split_lines ({split_lines}); \
             split the ticket into 2 or 3 slices",
            estimate.unwrap_or_default()
        ));
    }
    faults
}

fn slice_faults(split: &Value) -> Vec<String> {
    let shape = || {
        "`split`: must be a list of 2 or 3 slices, each {\"title\", \"body\", \"leaves\"}"
            .to_string()
    };
    let Some(items) = split.as_array() else {
        return vec![shape()];
    };
    if !SLICES.contains(&items.len()) {
        return vec![format!("`split`: {} slices, must be 2 or 3", items.len())];
    }
    let mut faults = Vec::new();
    for (n, item) in items.iter().enumerate() {
        let Some(map) = item.as_object() else {
            return vec![shape()];
        };
        for key in map.keys() {
            if !["title", "body", "leaves"].contains(&key.as_str()) {
                faults.push(format!("`split` slice {}: `{key}` is not a field", n + 1));
            }
        }
        for key in ["title", "body", "leaves"] {
            if map
                .get(key)
                .and_then(Value::as_str)
                .is_none_or(|text| text.trim().is_empty())
            {
                faults.push(format!("`split` slice {}: `{key}` must be filled", n + 1));
            }
        }
    }
    faults
}

/// The slices of a job's `split` whose body does not open with its two
/// parts. A split by hand is not asked: its filer is warned instead.
fn opening_faults(split: &Value) -> Vec<String> {
    let slices = split.as_array().into_iter().flatten().enumerate();
    slices
        .filter_map(|(n, slice)| {
            let body = slice["body"]
                .as_str()
                .filter(|text| !text.trim().is_empty())?;
            let fault = crate::values::ticket_body::opening_fault(body)?;
            Some(format!(
                "`split` slice {}: `body` must open with `## Problem` then `## After this`, \
                 each with text: {fault}",
                n + 1
            ))
        })
        .collect()
}

/// Whether a questions form gives no estimate, or one over `limit`, and no
/// split. No estimate at all is as unchecked as an oversized one.
pub fn lacks_split(form: &Value, limit: u32) -> bool {
    let over = form["estimate"]
        .as_u64()
        .is_none_or(|lines| lines > u64::from(limit));
    let split = &form["split"];
    let given = !split.is_null() && split.as_array().is_none_or(|items| !items.is_empty());
    over && !given
}

/// The `split_lines` a job's end is held to.
pub enum SplitLimit {
    /// What the store was given when it was opened.
    Held,
    /// The caller has not worked it out from the stored settings yet.
    Unread,
    /// Worked out for `repo` from `settings`, or, with none, for a read of
    /// them that failed.
    Read {
        repo: String,
        settings: Option<Vec<SettingRow>>,
        lines: u32,
    },
}

impl Store {
    /// The `split_lines` this store was given for `repo`, or the default.
    pub fn held_split_lines(&self, repo: &str) -> u32 {
        self.split_lines
            .get(repo)
            .copied()
            .unwrap_or(crate::values::constants::DEFAULT_SPLIT_LINES)
    }

    /// The limit to hold a form for `repo` to, or, when `limit` does not
    /// answer for the settings stored now, those settings.
    pub(super) fn split_limit(
        &self,
        repo: &str,
        limit: &SplitLimit,
    ) -> Result<u32, Result<Vec<SettingRow>, StoreError>> {
        match limit {
            SplitLimit::Held => Ok(self.held_split_lines(repo)),
            SplitLimit::Unread => Err(self.settings()),
            SplitLimit::Read {
                repo: read_for,
                settings,
                lines,
            } => {
                let now = self.settings();
                match read_for == repo && now.as_ref().ok() == settings.as_ref() {
                    true => Ok(*lines),
                    false => Err(now),
                }
            }
        }
    }

    /// Whether `ticket` is a slice: a `ticket.split` on its record lists it
    /// among the slices.
    pub fn is_slice(&self, ticket: TicketId) -> Result<bool, StoreError> {
        self.ticket(ticket)?;
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events INDEXED BY events_ticket_name
             WHERE ticket_id = ?1 AND name = ?2 AND json_type(payload, '$.slices') = 'array'
             AND EXISTS (SELECT 1 FROM json_each(payload, '$.slices')
                         WHERE type = 'text' AND value = ?3))",
            rusqlite::params![ticket.0, TICKET_SPLIT, ticket.to_string()],
            |row| row.get(0),
        )?)
    }

    /// Whether `ticket` is part of split work: a `ticket.split` is on its
    /// record, as a slice or as the ticket that was split.
    pub fn is_split_work(&self, ticket: TicketId) -> Result<bool, StoreError> {
        self.ticket(ticket)?;
        Ok(self.last_event_named(ticket, TICKET_SPLIT)?.is_some())
    }

    /// The `job` node that ran the ticket's newest questions pass: the name
    /// its `questions.done` event records, which a custom pipeline may give
    /// other than `questions`. A record with none reads as `questions`.
    pub fn questions_node(&self, ticket: TicketId) -> Result<String, StoreError> {
        self.ticket(ticket)?;
        Ok(self
            .last_event_named(ticket, "questions.done")?
            .and_then(|payload| payload["node"].as_str().map(str::to_string))
            .unwrap_or_else(|| "questions".to_string()))
    }

    /// Whether the triage role ruled that `ticket` stays whole.
    pub fn is_whole(&self, ticket: TicketId) -> Result<bool, StoreError> {
        self.ticket(ticket)?;
        Ok(self.last_event_named(ticket, TICKET_WHOLE)?.is_some())
    }

    /// File `slices` for the split of the held ticket, in one transaction
    /// with `rows` on it: each slice in the parent's repo, kind and tier,
    /// filed by the parent's filer, blocked by the slice before it, with the
    /// parent's priority, milestone, `host:` and `not-harness:` marks.
    /// `ticket.split` goes on each slice and then on the parent, after
    /// `rows`; `close` is called with the slice ids for the parent's last rows
    /// (its close request). Returns the slices in order.
    pub fn file_split(
        &self,
        held: Held<'_>,
        rows: &[(String, Value)],
        slices: &[Slice],
        estimate: u32,
        close: impl FnOnce(&[TicketId]) -> Vec<(String, Value)>,
    ) -> Result<Vec<TicketId>, StoreError> {
        self.while_held(held, || {
            self.file_slices(held.ticket, rows, slices, estimate, close)
        })
    }

    /// The triage role's split by hand, at a `too_big` or `plan_review`
    /// park: the same filing
    /// as [`Store::file_split`], in one transaction with the parent's close
    /// request, so the slices are recorded as slices (no questions step
    /// splits them again), the parent's dependents wait on the last slice,
    /// and the parent closes "split into ...". Only the repo's triage role
    /// may, and only while `ticket` is parked `too_big` or `plan_review`. `slices` is the
    /// questions form's `split` list. Returns the slices in order.
    pub fn split_by_hand(
        &self,
        ticket: TicketId,
        by: &str,
        slices: &Value,
    ) -> Result<Vec<TicketId>, StoreError> {
        let refuse = |reason: String| StoreError::Refused { ticket, reason };
        let faults = slice_faults(slices);
        if !faults.is_empty() {
            return Err(refuse(faults.join("; ")));
        }
        let slices: Vec<Slice> = serde_json::from_value(slices.clone())?;
        let tx = self.transaction()?;
        let park = self.open_park_event(ticket)?;
        use crate::values::step::ParkReason;
        let parked =
            match park
                .as_ref()
                .and_then(|row| match crate::values::event::Event::from_row(row) {
                    Ok(crate::values::event::Event::Parked(report)) => Some(report.reason),
                    _ => None,
                }) {
                Some(ParkReason::TooBig) => "too_big",
                // A role's plan review splits as a too-big park does (t-1260).
                Some(ParkReason::PlanReview) => "plan_review",
                _ => {
                    return Err(refuse(format!(
                        "{ticket} is not parked too_big or plan_review: only a ticket parked at \
                     one of them is split by hand"
                    )));
                }
            };
        // The recorded taker: a park moved by hand, or opened before a
        // routing change, is split by the role holding it.
        let taker = match self.open_park(ticket)? {
            Some(park) => park.addressee,
            None => {
                let repo = self.ticket(ticket)?.repo;
                self.routing.taker_in(parked, None, Some(&repo))
            }
        };
        // Admin passes every role check (identities.md, section 1).
        if by != taker && by != super::ADMIN {
            return Err(refuse(format!(
                "{ticket} is parked {parked}: only {taker}, its park's taker, splits it"
            )));
        }
        let filed = self.file_slices(ticket, &[], &slices, 0, |filed| {
            let named: Vec<String> = filed.iter().map(ToString::to_string).collect();
            let close = crate::values::event::Event::CloseRequested {
                reason: format!("split into {}", named.join(", ")),
                by: by.to_string(),
            };
            close.to_record().into_iter().collect()
        })?;
        tx.execute("DELETE FROM claims WHERE ticket_id = ?1", [ticket.0])?;
        tx.commit()?;
        Ok(filed)
    }

    /// The filing of [`Store::file_split`], inside the caller's transaction.
    pub(super) fn file_slices(
        &self,
        parent: TicketId,
        rows: &[(String, Value)],
        slices: &[Slice],
        estimate: u32,
        close: impl FnOnce(&[TicketId]) -> Vec<(String, Value)>,
    ) -> Result<Vec<TicketId>, StoreError> {
        {
            let held_ticket = parent;
            let parent = self.ticket(parent)?;
            let problem = parent_problem(&parent.body);
            let mut filed: Vec<TicketId> = Vec::new();
            for (n, slice) in slices.iter().enumerate() {
                let mut body = format!(
                    "{}\n\nSlice {} of {} of {}: {}. It leaves working: {}",
                    slice.body.trim_end(),
                    n + 1,
                    slices.len(),
                    parent.id,
                    parent.title,
                    slice.leaves.trim(),
                );
                // A slice keeps its parent's evidence (t-1250), under its own
                // heading, unless it is the slice's own problem word for word.
                if let Some(problem) = problem.as_deref()
                    && section(&slice.body, "problem").as_deref() != Some(problem)
                {
                    body.push_str("\n\n## ");
                    body.push_str(PARENT_PROBLEM);
                    body.push_str("\n\n");
                    body.push_str(problem);
                }
                let new = NewTicket {
                    github_issue: None,
                    repo: parent.repo.clone(),
                    title: slice.title.trim().to_string(),
                    body,
                    kind: parent.kind,
                    internal: parent.internal,
                    blocked_by: filed.last().copied().into_iter().collect(),
                    tier: parent.tier,
                };
                let moved = Moved {
                    milestone: parent.milestone.clone(),
                    labels: parent.labels.clone(),
                    ..Moved::default()
                };
                let ticket = self.new_ticket_moved_by(Some(&parent.filed_by), &new, &moved)?;
                self.copy_split_merge_hold(parent.id, ticket.id)?;
                self.conn.execute(
                    "UPDATE tickets SET priority = (SELECT priority FROM tickets WHERE id = ?2),
                         priority_by = (SELECT priority_by FROM tickets WHERE id = ?2),
                         priority_why = (SELECT priority_why FROM tickets WHERE id = ?2),
                         priority_at = (SELECT priority_at FROM tickets WHERE id = ?2)
                     WHERE id = ?1",
                    [ticket.id.0, parent.id.0],
                )?;
                // A slice runs where its parent may (t-1109): the parent's
                // `host:` and `not-harness:` marks go on it as it is filed.
                self.copy_host_labels(parent.id, ticket.id)?;
                if parent.host_mark.is_some() {
                    self.set_host_mark(ticket.id, parent.host_mark.as_deref(), &parent.filed_by)?;
                }
                for harness in &parent.not_harness {
                    self.set_not_harness(ticket.id, harness, false, &parent.filed_by)?;
                }
                filed.push(ticket.id);
            }
            // Whatever waited on the parent now waits on the last slice: the
            // parent's close would otherwise release it before any of the
            // work has landed.
            if let Some(last) = filed.last().copied() {
                let mut statement = self
                    .conn
                    .prepare("SELECT ticket_id FROM deps WHERE blocked_by = ?1")?;
                let dependents: Vec<i64> = statement
                    .query_map([parent.id.0], |row| row.get(0))?
                    .collect::<Result<_, _>>()?;
                for dependent in dependents {
                    if filed.iter().any(|slice| slice.0 == dependent) {
                        continue;
                    }
                    self.conn.execute(
                        "INSERT OR IGNORE INTO deps (ticket_id, blocked_by) VALUES (?1, ?2)",
                        [dependent, last.0],
                    )?;
                    self.open_block(TicketId(dependent), last)?;
                }
            }
            // A rule the parent was to write is written by a slice now: the
            // parent's close would otherwise lapse its decision.
            let bodies: Vec<(TicketId, &str)> = filed
                .iter()
                .copied()
                .zip(slices.iter().map(|slice| slice.body.as_str()))
                .collect();
            self.hand_on_doc_ticket(parent.id, &bodies)?;
            let split = json!({"parent": parent.id, "slices": filed, "estimate": estimate});
            for slice in &filed {
                self.append_event(*slice, TICKET_SPLIT, &split)?;
            }
            for (name, payload) in rows {
                self.append_event(held_ticket, name, payload)?;
            }
            self.append_event(held_ticket, TICKET_SPLIT, &split)?;
            for (name, payload) in close(&filed) {
                self.append_event(held_ticket, &name, &payload)?;
            }
            Ok(filed)
        }
    }
}

/// The problem a parent states, for its slices: its `## Problem` section
/// when it has one with text, else its prose before `Done when`, either as a
/// `## Done when` heading or a line opening `Done when`, without the
/// headings in it.
fn parent_problem(body: &str) -> Option<String> {
    if let Some(problem) = section(body, "problem").filter(|text| !text.is_empty()) {
        return Some(problem);
    }
    let text = intro(body)?;
    let prose: Vec<&str> = text
        .lines()
        .take_while(|line| !line.trim_start().starts_with("Done when"))
        .filter(|line| !line.starts_with('#'))
        .collect();
    let prose = prose.join("\n").trim().to_string();
    (!prose.is_empty()).then_some(prose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_question_records_ignore_unrelated_history() {
        let (mut store, _) = crate::store::testing::store();
        let id = crate::store::testing::ticket(&store, "slice", &[]).id;
        store
            .append_event(id, TICKET_SPLIT, &json!({"slices": [id.to_string()]}))
            .unwrap();
        store.append_event(id, TICKET_WHOLE, &json!({})).unwrap();
        store
            .append_event(id, "questions.done", &json!({"node": "custom"}))
            .unwrap();
        for _ in 0..100 {
            store.append_event(id, "padding", &json!({})).unwrap();
        }
        let operation = crate::store::testing::count_operation(&mut store);
        assert!(store.is_slice(id).unwrap());
        assert!(store.is_split_work(id).unwrap());
        assert!(store.is_whole(id).unwrap());
        assert_eq!(store.questions_node(id).unwrap(), "custom");
        assert!(operation.taken().event_rows <= 3);
        drop(operation);
        store
            .append_event(id, "questions.done", &json!({}))
            .unwrap();
        assert_eq!(store.questions_node(id).unwrap(), "questions");
        assert!(store.is_slice(TicketId(i64::MAX)).is_err());
    }

    /// t-1250: a slice takes its parent's `## Problem`, else the prose
    /// before `Done when`, else nothing.
    #[test]
    fn a_parents_problem_is_its_section_else_its_opening_prose() {
        let headed = "## Problem\n\nIt breaks.\n\n## After\n\nIt works.\n";
        assert_eq!(parent_problem(headed).as_deref(), Some("It breaks."));
        let prose = "The file is too long.\n\nEvery ticket conflicts.\n\nDone when: split.\n";
        assert_eq!(
            parent_problem(prose).as_deref(),
            Some("The file is too long.\n\nEvery ticket conflicts.")
        );
        let heading = "It is slow.\n\n## Done when\n\n- [ ] fast\n";
        assert_eq!(parent_problem(heading).as_deref(), Some("It is slow."));
        assert_eq!(parent_problem("## Done when\n\n- [ ] x\n"), None);
        // Prose under another heading is the problem without the heading.
        let background = "## Background\n\nThe tests conflict.\n\n## Done when\n\n- [ ] x\n";
        assert_eq!(
            parent_problem(background).as_deref(),
            Some("The tests conflict.")
        );
    }

    fn slice(title: &str) -> Value {
        let body = "## Problem\n\nIt breaks.\n\n## After this\n\nIt works.";
        json!({"title": title, "body": body, "leaves": "main green"})
    }

    #[test]
    fn an_estimate_over_split_lines_needs_a_split_unless_the_ticket_is_a_slice() {
        let over = json!({"questions": [], "estimate": 1200});
        assert_eq!(split_faults(&over, 800, false).len(), 1);
        assert!(split_faults(&over, 800, false)[0].contains("required"));
        assert!(split_faults(&over, 800, true).is_empty());
        assert!(split_faults(&json!({"questions": [], "estimate": 800}), 800, false).is_empty());
        assert!(split_faults(&json!({"questions": []}), 800, true).is_empty());
        let missing = split_faults(&json!({"questions": []}), 800, false);
        assert!(missing[0].contains("`estimate`: required"), "{missing:?}");
        // Unresolved questions park first, even with an estimate over the limit.
        let asking = json!({"questions": ["Which API?"], "estimate": 1200});
        assert!(split_faults(&asking, 800, false).is_empty());
        assert!(split_faults(&json!({"questions": ["Which?"]}), 800, false).is_empty());
        let split = json!({"estimate": 1200, "split": [slice("a"), slice("b"), slice("c")]});
        assert!(split_faults(&split, 800, false).is_empty());
    }

    #[test]
    fn a_split_needs_two_or_three_filled_slices_and_an_estimate_over_the_limit() {
        let one = json!({"estimate": 1200, "split": [slice("a")]});
        assert_eq!(
            split_faults(&one, 800, false),
            vec!["`split`: 1 slices, must be 2 or 3"]
        );
        let four =
            json!({"estimate": 1200, "split": [slice("a"), slice("b"), slice("c"), slice("d")]});
        assert_eq!(split_faults(&four, 800, false).len(), 1);
        let blank = json!({"estimate": 1200, "split": [slice("a"), {"title": "b", "body": " "}]});
        let faults = split_faults(&blank, 800, false);
        assert!(
            faults.iter().any(|f| f.contains("slice 2: `body`")),
            "{faults:?}"
        );
        assert!(
            faults.iter().any(|f| f.contains("slice 2: `leaves`")),
            "{faults:?}"
        );
        let small = json!({"estimate": 300, "split": [slice("a"), slice("b")]});
        assert!(split_faults(&small, 800, false)[0].contains("only with an `estimate`"));
        let asking =
            json!({"questions": ["Which?"], "estimate": 1200, "split": [slice("a"), slice("b")]});
        assert!(split_faults(&asking, 800, false)[0].contains("not with `questions`"));
        let on_slice = json!({"estimate": 1200, "split": [slice("a"), slice("b")]});
        assert!(split_faults(&on_slice, 800, true)[0].contains("not split again"));
        let huge = json!({"estimate": 4_294_967_296_u64, "split": [slice("a"), slice("b")]});
        assert!(split_faults(&huge, 800, false)[0].contains("`estimate`: at most"));
        let text = json!({"estimate": 1200, "split": "two parts"});
        assert!(split_faults(&text, 800, false)[0].contains("must be a list"));
    }

    #[test]
    fn a_jobs_slice_without_its_opening_parts_is_named() {
        let bare = json!({"title": "b", "body": "## Done when", "leaves": "main green"});
        let split = json!({"estimate": 1200, "split": [slice("a"), bare]});
        let faults = split_faults(&split, 800, false);
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert!(faults[0].contains("slice 2"), "{faults:?}");
        assert!(faults[0].contains("`## Problem`"), "{faults:?}");
    }
}
