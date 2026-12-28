//! The commit history the fake git is told about: trees, parents and the
//! merge base (t-847 adds `add_commit` and `on_base`).

use super::FakeGit;
use crate::types::CommitSha;

impl FakeGit {
    /// Return this error from ancestry reads until cleared.
    pub fn ancestry_error(&self, error: Option<crate::ports::PortError>) {
        *self.ancestry_error.borrow_mut() = error;
    }

    /// Fail the next `count` ancestry reads.
    pub fn fail_ancestry_reads(&self, count: u32) {
        self.fail_ancestry.set(count);
    }

    /// Make tree reads of these commits fail.
    pub fn unread_trees(&self, commits: &[&str]) {
        *self.unread_trees.borrow_mut() = commits.iter().map(|c| CommitSha((*c).into())).collect();
    }
    /// Give `commit` the tree `tree`, as a commit that changes no file has
    /// its parent's.
    pub fn set_tree(&self, commit: &str, tree: &str) {
        self.trees
            .borrow_mut()
            .insert(CommitSha(commit.to_string()), tree.to_string());
    }

    /// Make `commit` a branch commit whose parent is `parent`.
    pub fn add_commit(&self, commit: &str, parent: &str) {
        self.parents
            .borrow_mut()
            .insert(CommitSha(commit.to_string()), CommitSha(parent.to_string()));
    }

    /// Make `base` where every commit left main, as when main moved and was
    /// merged in; `None` as when they share no commit.
    pub fn set_merge_base(&self, base: Option<&str>) {
        *self.merge_base.borrow_mut() = base.map(|base| CommitSha(base.to_string()));
    }

    /// What the branch added since the merge base, for `base_holds`: each
    /// a path, a `<path>:<line>` or a quote (t-1024).
    pub fn set_branch_adds(&self, adds: &[&str]) {
        *self.branch_adds.borrow_mut() = adds.iter().map(|add| add.to_string()).collect();
    }

    /// Give the merge commit `commit` the parents `parents`, head first.
    pub fn set_parents(&self, commit: &str, parents: &[&str]) {
        self.merges.borrow_mut().insert(
            CommitSha(commit.to_string()),
            parents
                .iter()
                .map(|sha| CommitSha(sha.to_string()))
                .collect(),
        );
    }

    /// Whether main holds `commit`: the base and any commit the fake did not
    /// make on a branch.
    pub(super) fn on_base(&self, commit: &str) -> bool {
        !self
            .parents
            .borrow()
            .contains_key(&CommitSha(commit.to_string()))
    }
}
