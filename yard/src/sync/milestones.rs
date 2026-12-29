//! A finished milestone, one with no open ticket, is closed on GitHub, and
//! opened again when an open ticket takes it
//! (`docs/design/console-api.md`, "Milestones").
//!
//! Holds: Which milestones are finished, told to GitHub when that changes.
//!
//! Edit it for: What GitHub shows of a milestone's state.

use std::collections::BTreeMap;

use super::SyncError;
use crate::ports::github::GitHub;
use crate::store::Store;

/// What GitHub was last told of each of a repo's milestones, by name:
/// whether it is finished, and whether GitHub had a milestone to tell.
pub type Told = BTreeMap<String, (bool, bool)>;

/// Tell GitHub which of `repo`'s milestones are finished. While `told` still
/// holds, GitHub is not called, and a failed call leaves it, so the next pass
/// tries again. A milestone GitHub did not have may be made there later, so
/// `look_again` asks for those once more.
pub fn retire_milestones(
    store: &Store,
    github: &dyn GitHub,
    repo: &str,
    told: &mut Told,
    look_again: bool,
) -> Result<(), SyncError> {
    let now: BTreeMap<String, bool> = store
        .milestone_list(Some(repo))?
        .into_iter()
        .map(|row| {
            let finished = row.finished();
            (row.name, finished)
        })
        .collect();
    let holds = now.len() == told.len()
        && now.iter().all(|(name, &finished)| {
            told.get(name)
                .is_some_and(|&(was, found)| was == finished && (found || !look_again))
        });
    if holds {
        return Ok(());
    }
    let found = github.set_milestones_closed(repo, &now)?;
    *told = now
        .into_iter()
        .map(|(name, finished)| {
            let had = found.contains(&name);
            (name, (finished, had))
        })
        .collect();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::github::NewIssue;
    use crate::ports::github::fake::FakeCodeHost;
    use crate::store::testing::store;
    use crate::store::{NewTicket, TicketKind};
    use crate::types::{TicketId, Tier};

    const REPO: &str = "example/widgets";

    fn ticket(store: &Store, milestone: &str) -> TicketId {
        let id = store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: REPO.to_string(),
                title: "Work".to_string(),
                body: "Body.".to_string(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::default(),
            })
            .unwrap()
            .id;
        store.set_milestone(id, Some(milestone)).unwrap();
        id
    }

    #[test]
    fn a_finished_milestone_is_closed_once_and_opened_again_once() {
        let (store, _clock) = store();
        let github = FakeCodeHost::new();
        for title in ["done", "other"] {
            github
                .create_issue(&NewIssue {
                    repo: REPO.to_string(),
                    title: title.to_string(),
                    body: String::new(),
                    labels: Vec::new(),
                    milestone: Some(title.to_string()),
                })
                .unwrap();
        }
        let first = ticket(&store, "done");
        ticket(&store, "other");
        let mut told = BTreeMap::new();
        let mut pass = || retire_milestones(&store, &github, REPO, &mut told, true).unwrap();
        pass();
        assert_eq!(github.milestone_writes(), []);
        store.close_ticket(first).unwrap();
        pass();
        pass();
        assert_eq!(github.milestone_writes(), [("done".to_string(), true)]);
        ticket(&store, "done");
        pass();
        pass();
        assert_eq!(
            github.milestone_writes(),
            [("done".to_string(), true), ("done".to_string(), false)]
        );
        assert_eq!(github.milestone_closed("other"), Some(false));
    }

    /// A start has told GitHub nothing, so what had finished before is closed.
    #[test]
    fn a_milestone_finished_before_the_start_is_closed() {
        let (store, _clock) = store();
        let github = FakeCodeHost::new();
        github
            .create_issue(&NewIssue {
                repo: REPO.to_string(),
                title: "Old".to_string(),
                body: String::new(),
                labels: Vec::new(),
                milestone: Some("old".to_string()),
            })
            .unwrap();
        let old = ticket(&store, "old");
        store.close_ticket(old).unwrap();
        retire_milestones(&store, &github, REPO, &mut Told::new(), false).unwrap();
        assert_eq!(github.milestone_closed("old"), Some(true));
    }

    /// A sync can make a milestone on GitHub, open, after this one found
    /// none there and with nothing about it changed here.
    #[test]
    fn a_finished_milestone_made_on_github_later_is_closed() {
        let (store, _clock) = store();
        let github = FakeCodeHost::new();
        let old = ticket(&store, "old");
        store.close_ticket(old).unwrap();
        let mut told = Told::new();
        retire_milestones(&store, &github, REPO, &mut told, true).unwrap();
        github
            .create_issue(&NewIssue {
                repo: REPO.to_string(),
                title: "Old".to_string(),
                body: String::new(),
                labels: Vec::new(),
                milestone: Some("old".to_string()),
            })
            .unwrap();
        retire_milestones(&store, &github, REPO, &mut told, false).unwrap();
        assert_eq!(github.milestone_closed("old"), Some(false));
        retire_milestones(&store, &github, REPO, &mut told, true).unwrap();
        assert_eq!(github.milestone_closed("old"), Some(true));
    }
}
