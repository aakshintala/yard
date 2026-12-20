//! The merge step's quarantine gate (repos.md section 2, "Quarantine
//! entries need an open ticket", t-1228, D-1228-1): a quarantine entry the
//! branch adds or changes must name an open ticket other than the one being
//! merged, and main's entries that name a closed ticket are recorded for
//! `yard status`.

use super::*;
use crate::config::QUARANTINE_DIR;
use crate::ports::git::DirFile;

/// The folders of the quarantine directory an entry file sits in: the
/// workspace folders, and the directory itself (the old place).
const QUARANTINE_FOLDERS: [&str; 3] = ["", "yard", "app"];

impl Conductor<'_> {
    /// Refuse the merge when the pushed head adds or changes a quarantine
    /// entry whose first line names a closed ticket or `ticket` itself,
    /// which closes when it merges: either leaves the test skipped with no
    /// one to bring it back. The ticket parks `job_failed` naming each such
    /// file and its ticket. Main's entries naming a closed ticket are recorded for the
    /// repo instead, which `yard status` lists. An entry is the branch's own
    /// change when the merge-base lacks it as it is, so a change made only
    /// on main never refuses. A failed read of main is an error.
    pub(super) fn quarantine_gate(
        &self,
        ticket: &Ticket,
        worktree: &Worktree,
        pushed: &CommitSha,
    ) -> Result<(), Halt> {
        let mut main = Vec::new();
        let mut branch = Vec::new();
        let mut at_base = Vec::new();
        // The merge-base reads the fetched main, so it comes after the
        // first `main_dir`; the branch's own changes are measured from it.
        let mut base = None;
        for (index, folder) in QUARANTINE_FOLDERS.into_iter().enumerate() {
            let dir = match folder {
                "" => QUARANTINE_DIR.to_string(),
                folder => format!("{QUARANTINE_DIR}/{folder}"),
            };
            // A failed read of main stops the gate: the merge must not go
            // on unchecked because a fetch failed once.
            let on_main = self.git.main_dir(worktree, &dir)?;
            let at = |files: Vec<DirFile>| {
                files
                    .into_iter()
                    .filter(|(name, _)| name != "README")
                    .map(|(name, text)| (format!("{dir}/{name}"), text))
                    .collect::<Vec<_>>()
            };
            if index == 0 {
                base = self.git.merge_base(worktree, pushed)?;
            }
            main.extend(at(on_main));
            if let Some(base) = &base {
                at_base.extend(at(self.git.dir_at(worktree, base, &dir)?));
            }
            branch.extend(at(self.git.dir_at(worktree, pushed, &dir)?));
        }
        let closed = |id: TicketId| -> Result<bool, StoreError> {
            match self.store.ticket(id) {
                Ok(named) => Ok(named.state == TicketState::Closed),
                Err(StoreError::NoTicket(_)) => Ok(false),
                Err(error) => Err(error),
            }
        };
        // Every entry on main that names a ticket is recorded; `yard status`
        // lists those whose ticket is closed when it is read.
        let stale: Vec<_> = main
            .iter()
            .filter_map(|(path, text)| Some((path.clone(), first_ticket(text)?)))
            .collect();
        self.store.set_stale_quarantine(&ticket.repo, &stale)?;
        let mut refused = Vec::new();
        for (path, text) in &branch {
            if at_base
                .iter()
                .any(|(held, was)| held == path && was == text)
            {
                continue;
            }
            let Some(named) = first_ticket(text) else {
                continue;
            };
            if named == ticket.id {
                refused.push(format!(
                    "{path} names {named}, this ticket, which closes when it merges"
                ));
            } else if closed(named)? {
                refused.push(format!("{path} names {named}, which is closed"));
            }
        }
        if refused.is_empty() {
            return Ok(());
        }
        Err(Halt::Park(ParkReport {
            step: Step::Merge,
            reason: ParkReason::JobFailed,
            seen: format!(
                "the merge check refused quarantine entries with no open ticket to bring \
                 their tests back:\n{}\nPoint each at an open ticket that fixes its test, \
                 or delete it, then unpark.",
                refused.join("\n")
            ),
            logs: Vec::new(),
        }))
    }
}

/// The ticket an entry file's first line names, if it names one.
fn first_ticket(text: &str) -> Option<TicketId> {
    text.lines().next()?.trim().parse().ok()
}
