//! The fake git: an in-memory repo whose worktrees, branches, merges and
//! repairs a test sets and reads.
//!
//! Edit it for: A change to the `Git` port, in the same PR as `mod.rs`, or a new
//! outcome a test needs to stage.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;

use super::{
    ClosedWorkflows, DirFile, EmptyPush, FileLines, FollowUp, Git, Located, MergeMain, MergeTree,
    Migrations, MovedLines, OnMain, PatchCommit, Remerged, Renumber, Renumbered, Resolution, Start,
    Undone, WorkflowFile, WorkflowFiles, Worktree, WorktreeState,
};
use crate::ports::PortError;
use crate::types::{CommitSha, TicketId};

/// The commit a branch starts from. It is the parent of the first commit made.
const BASE: &str = "c0";

mod history;
mod jobs;

/// Git with no repository behind it. Commits are named `c1`, `c2`, and so on,
/// and `c0` is the base the branch starts from.
pub struct FakeGit {
    named_saved_missing: RefCell<Vec<String>>,
    named_saved_bodies: RefCell<Vec<String>>,
    commits: Cell<u32>,
    head: RefCell<Option<CommitSha>>,
    /// Each commit's parent. `BASE` has none.
    parents: RefCell<HashMap<CommitSha, CommitSha>>,
    /// The empty commit `push_empty` made on each head.
    empties: RefCell<HashMap<CommitSha, CommitSha>>,
    pushed: RefCell<Vec<CommitSha>>,
    /// Every commit saved to the wip ref, oldest first.
    saved: RefCell<Vec<CommitSha>>,
    commit_messages: RefCell<Vec<String>>,
    /// Copies a repair leaves: path and whether yard owns unchanged bytes.
    repair_copies: RefCell<Vec<(String, bool)>>,
    /// Earlier work still readable after a successful repair.
    aside_copies: RefCell<Vec<String>>,
    /// How many of the next `save_wip` calls fail, as a push the remote
    /// refuses.
    fail_wip: Cell<u32>,
    keeps_refused: Cell<bool>,
    /// What a refused `save_wip` says instead of GitHub's workflow refusal.
    wip_error: RefCell<Option<String>>,
    /// yardd's clone's kept saves: each branch and the commit it keeps.
    kept: RefCell<Vec<(String, CommitSha)>>,
    /// A real checkout `worktree_diff` and `save_wip` read and save instead
    /// of answering from the fake.
    real: RefCell<Option<(super::live::LiveGit, Worktree)>>,
    /// Each patch `commit_patch` committed, and the reason it refuses with.
    patches: RefCell<Vec<String>>,
    patch_refused: RefCell<Option<String>>,
    /// The next `commit_patch` commits and then fails.
    die_after_patch: Cell<bool>,
    /// The first `save_wip` after the next `commit_patch` fails.
    fail_patch_save: Cell<bool>,
    fail_commit: Cell<bool>,
    fail_take_main: Cell<bool>,
    /// The next `push` fails as GitHub refuses a workflow push.
    refuse_workflow_push: Cell<bool>,
    /// The next `push` fails as a network error would, pushing nothing.
    fail_push: Cell<bool>,
    merge_main: RefCell<MergeMain>,
    /// The next conflict probe fails with this error.
    conflict_probe_error: RefCell<Option<PortError>>,
    /// How many `merge_main` calls still find main in the branch before
    /// `merge_main` holds; see [`FakeGit::set_merge_main_after`].
    merge_main_after: Cell<u32>,
    /// Each merge of main, with the commit it merged onto.
    main_merges: RefCell<HashMap<CommitSha, CommitSha>>,
    /// What the next `renumber_migrations` on a merge of main renames; see
    /// [`FakeGit::set_renumber`].
    renumber: RefCell<Vec<Renumber>>,
    /// How many times `renumber_migrations` was called.
    renumber_calls: Cell<u32>,
    /// The commits [`Git::renumber_migrations`] put on top of a job's.
    renumber_commits: RefCell<Vec<CommitSha>>,
    removed: RefCell<Vec<Worktree>>,
    /// Edit jobs' worktrees and pushes.
    jobs: jobs::Jobs,
    fail_remove: Cell<bool>,
    /// The next `merge_main` fails, as a pass that dies after its worktree
    /// is made.
    fail_merge: Cell<bool>,
    /// A real checkout `merge_main` also merges main into, so git's own
    /// refusal reaches the caller; see [`FakeGit::merge_main_in`].
    real_merge: RefCell<Option<(super::live::LiveGit, Worktree)>>,
    fail_diff_stat: Cell<bool>,
    /// How many times `worktree` was called.
    worktrees: Cell<u32>,
    /// How many of those were `fresh_worktree`.
    fresh: Cell<u32>,
    /// The tickets with a worktree now, and how many were made in all: a
    /// call for a ticket in the first is found, not made.
    existing: RefCell<Vec<TicketId>>,
    made: Cell<u32>,
    deleted: RefCell<Vec<String>>,
    unchanged: Cell<u32>,
    changed_paths: RefCell<Vec<String>>,
    fail_changed_paths: Cell<bool>,
    already_on_main: RefCell<Option<OnMain>>,
    /// A worktree path the host-check reads (`pushed_paths`, `merge_base`,
    /// `tree`) refuse, as a path another host recorded.
    barred: RefCell<Option<std::path::PathBuf>>,
    /// The worktree path each of those reads was given, in order.
    read_paths: RefCell<Vec<std::path::PathBuf>>,
    /// What `branch_lines` returns.
    branch_lines: RefCell<Vec<FileLines>>,
    /// What `moved_lines` returns.
    moved_lines: RefCell<Vec<MovedLines>>,
    /// What `lines_between` returns, whatever the commits; unset, it
    /// fails, so a verify is not resumed unless a test sets a fix's diff.
    lines_between: RefCell<Option<Vec<FileLines>>>,
    /// `pushed_paths` for one commit, over the list above.
    pushed_paths_of: RefCell<HashMap<String, Vec<String>>>,
    workflows: RefCell<Vec<String>>,
    /// What `workflow_files` returns.
    workflow_files: RefCell<Vec<WorkflowFile>>,
    /// The workflow paths main changed after the branch forked, which the
    /// branch never touched: `workflow_files`' `behind`. GitHub refuses a
    /// first push while any is left; a clean `merge_main` clears them.
    workflow_behind: RefCell<Vec<String>>,
    /// The remote branch's head `workflow_files` read: `None`, no branch.
    remote_head: RefCell<Option<CommitSha>>,
    /// The commit the next push rebuilds the head as, on the remote head.
    rebuild: RefCell<Option<CommitSha>>,
    /// The workflow paths a close's saved commit changes. GitHub refuses
    /// the save of each one the closed ref does not hold yet.
    closed_workflows: RefCell<Vec<String>>,
    /// The workflow paths a holder of `workflows` pushed to the closed ref.
    closed_held: RefCell<Vec<String>>,
    /// yardd's clone's parked refs: each branch and the head it keeps.
    parked: RefCell<Vec<(String, CommitSha)>>,
    /// The next `save_parked` fails, as a bundle that never arrived.
    fail_save_parked: Cell<bool>,
    /// The next `save_closed` is refused for want of `workflows`, though
    /// no compare saw a workflow change.
    refuse_save_workflows: Cell<bool>,
    /// Paths `on_main` leaves out: every other path is at main.
    not_on_main: RefCell<Vec<String>>,
    /// What `differ_from` names, whatever the worktree holds.
    differ_from: RefCell<Vec<String>>,
    /// Lines `has_line` finds in no file: every other non-empty line is
    /// in every file.
    absent_lines: RefCell<Vec<String>>,
    /// Quotes `main_holds` finds in no file at main: every other quote is
    /// in every file `on_main` keeps.
    absent_on_main: RefCell<Vec<String>>,
    /// What `base_holds` finds the branch added since the merge base: a
    /// path (the base lacks the file), `<path>:<line>` (the branch added
    /// that line) or a quote (in no file at the base).
    branch_adds: RefCell<Vec<String>>,
    /// The files `main_dir` reads at main, by directory: a directory not
    /// here is not on main.
    main_dirs: RefCell<HashMap<String, Vec<DirFile>>>,
    /// Whether `main_dir` fails, as an unreadable base does.
    main_unreadable: Cell<bool>,
    /// The files `dir_at` reads at any commit, by directory.
    branch_dirs: RefCell<HashMap<String, Vec<DirFile>>>,
    /// The files `dir_at` reads at one commit, by commit and directory: it
    /// wins over `branch_dirs`, as a branch whose head moved on reads the old
    /// commit.
    commit_dirs: RefCell<HashMap<(String, String), Vec<DirFile>>>,
    /// Calls to `is_ancestor` left before the head moves, and where to.
    /// An ancestry read returns this error while set.
    ancestry_error: RefCell<Option<PortError>>,
    /// Fail this many upcoming ancestry reads.
    fail_ancestry: Cell<u32>,
    /// Commits whose tree reads fail.
    unread_trees: RefCell<Vec<CommitSha>>,
    fail_wip_tree: Cell<bool>,
    moves_on_ancestor: RefCell<Option<(u32, CommitSha)>>,
    /// Calls to `changed` left before the head moves, and where to.
    moves_on_changed: RefCell<Option<(u32, CommitSha)>>,
    /// A conflicted merge left in progress: the head, main and the paths.
    merging: RefCell<Option<(CommitSha, CommitSha, Vec<String>)>>,
    /// The paths `take_main` resolved to main's copy, in order.
    taken: RefCell<Vec<String>>,
    /// What a job leaves in a worktree with a merge in progress.
    repair: Cell<FakeRepair>,
    /// The parents of each merge commit, first parent first.
    merges: RefCell<HashMap<CommitSha, Vec<CommitSha>>>,
    /// The paths whose content at the head holds conflict markers.
    markers: RefCell<Vec<String>>,
    /// Committed marker paths, carried down first-parent history.
    marker_commits: RefCell<HashMap<CommitSha, Vec<String>>>,
    /// Merges of main whose tree a role changed by hand: git's own merge of
    /// the parents gives another tree.
    by_hand: RefCell<Vec<CommitSha>>,
    /// Remote branches `worktree_on` does not find.
    missing: RefCell<Vec<String>>,
    /// Each commit `scratch_checkout` was asked for, oldest first.
    scratched: RefCell<Vec<CommitSha>>,
    /// The tickets whose scratch checkout stands: made by `scratch_checkout`,
    /// gone with `remove_worktree`, as the live port's is.
    scratch_standing: RefCell<Vec<TicketId>>,
    /// The tickets `remove_scratch_checkout` was called for, in order.
    scratch_removed: RefCell<Vec<TicketId>>,
    /// Whether `scratch_checkout` finds no commit on the remote.
    scratch_gone: Cell<bool>,
    /// Run at each `scratch_checkout`, before it answers.
    on_scratch: RefCell<Option<Box<dyn Fn() + Send>>>,
    /// Remote branches that `worktree_on` finds once, then not.
    vanishing: RefCell<Vec<String>>,
    /// The remote branch each `worktree_on` started from, oldest first.
    started_on: RefCell<Vec<String>>,
    /// Each worktree branch `worktree_on` made, with the remote branch it
    /// pushes to.
    tracking: RefCell<HashMap<String, String>>,
    /// Each merge a job finished from a conflict, with the files that
    /// conflicted.
    conflicted: RefCell<HashMap<CommitSha, Vec<String>>>,
    /// The paths `state` names as uncommitted.
    uncommitted: RefCell<Vec<String>>,
    /// The uncommitted paths each ticket's latest save held, by ticket.
    saved_paths: RefCell<HashMap<TicketId, Vec<String>>>,
    /// Each closed ticket's saved commit, by ticket, while its ref lives.
    closed: RefCell<HashMap<TicketId, CommitSha>>,
    /// The next `save_closed` fails, as a refused push.
    fail_save: Cell<bool>,
    /// How many times `save_closed` ran against a worktree, failed or not.
    saves: Cell<u32>,
    /// The next `state` fails, as a worktree git cannot read.
    fail_state: Cell<bool>,
    fail_unused_save: Cell<bool>,
    fail_after_delete: Cell<bool>,
    /// What the remerge diff of every merge a job finishes shows, when set:
    /// its files, the binary conflicted files and the undone changes. Unset,
    /// each conflicted file shows with no line added or removed.
    remerge: RefCell<Option<Remerge>>,
    /// The files `follow_up` shows for the commits after a merge; none by
    /// default.
    follow_up: RefCell<Vec<Remerged>>,
    /// The diff of the branch against main, as `diff_stat` gives it.
    diff_stat: RefCell<String>,
    /// The worktree's diff against its head, as `worktree_diff` gives it.
    worktree_diff: RefCell<String>,
    /// What the next `locate` answers; `Here` when unset.
    locate: RefCell<Option<Located>>,
    /// The `start` each `locate` was called with, in order.
    located_starts: RefCell<Vec<Start>>,
    /// The save a reroot kept aside, which `restore_saved` lays and clears.
    kept_save: RefCell<Option<CommitSha>>,
    /// Each save `restore_saved` laid, in order.
    restored: RefCell<Vec<CommitSha>>,
    /// What `unused_save` answers.
    unused_save: RefCell<Option<CommitSha>>,
    /// Each remote branch `push_saved` wrote, with its head.
    branches: RefCell<HashMap<String, CommitSha>>,
    /// Workflow compare results for kept saves being handed back.
    saved_workflows: RefCell<HashMap<CommitSha, Vec<WorkflowFile>>>,
    /// Called with the branch at the start of each `push_saved`. Unit tests
    /// only: it is not `Send`.
    #[cfg(test)]
    on_push_saved: RefCell<Option<PushHook>>,
    /// The tree of each commit given one; any other commit's is
    /// `tree-<sha>`, its own.
    trees: RefCell<HashMap<CommitSha, String>>,
    /// Where every commit left main: `c0`, the fake's base, until
    /// [`FakeGit::set_merge_base`] says otherwise.
    merge_base: RefCell<Option<CommitSha>>,
    /// What `main_head` answers.
    main_head: RefCell<CommitSha>,
    /// The diff `follow_up` gives up to each commit given one, whatever it
    /// starts from: the PR's diff at that head.
    branch_diffs: RefCell<HashMap<CommitSha, String>>,
    /// Once [`FakeGit::track_changes`] is called, whether the worktree holds
    /// a change: what `changed` answers, before any other rule.
    dirty: Cell<Option<bool>>,
    /// Whether the next `reset_keep` finds an edit it would overwrite.
    edit_at_reset_keep: Cell<bool>,
    /// The head read after the next `reset_keep` fails, once (a worker gone).
    head_fails_after_reset_keep: Cell<u8>,
    head_moves_after_reset_keep: RefCell<Option<CommitSha>>,
    /// What the next `discard_strays` finds, and each discard so far: the
    /// head it reset to and the paths it found.
    strays: RefCell<Vec<String>>,
    discards: RefCell<Vec<(CommitSha, Vec<String>)>>,
    /// Make the next `discard_strays` fail, as a pass cut off mid-discard.
    fail_discard: Cell<bool>,
}

#[cfg(test)]
type PushHook = Box<dyn Fn(&str)>;

/// A resolution's shape: its remerged files, its binary conflicted files and
/// what it undid.
type Remerge = (Vec<Remerged>, Vec<String>, Vec<Undone>);

/// What the job sent a conflicted merge leaves in the worktree, seen at the
/// first `changed` after the conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FakeRepair {
    /// A merge commit of the head and main, every marker resolved.
    #[default]
    Merged,
    /// A merge commit of the head and main, the conflicted paths still
    /// holding markers.
    Markers,
    /// The merge still in progress, nothing committed.
    NoCommit,
    /// The merge dropped and a plain commit made on the head: no merge
    /// commit.
    Plain,
    /// A merge commit of the head and a later main, `<main>+1`, whose
    /// history holds the main asked for, every marker resolved.
    NewerMain,
    /// As `NewerMain`, but the merged commit is no longer in main's history.
    NewerMainOffMain,
    /// A merge commit of the head and an older main, `<main>-1`, which the
    /// main asked for holds, every marker resolved.
    OlderMain,
}

impl FakeGit {
    pub fn new() -> FakeGit {
        FakeGit {
            commits: Cell::new(0),
            head: RefCell::new(None),
            parents: RefCell::new(HashMap::new()),
            empties: RefCell::new(HashMap::new()),
            pushed: RefCell::new(Vec::new()),
            saved: RefCell::new(Vec::new()),
            commit_messages: RefCell::new(Vec::new()),
            repair_copies: RefCell::new(Vec::new()),
            aside_copies: RefCell::new(Vec::new()),
            fail_wip: Cell::new(0),
            keeps_refused: Cell::new(false),
            wip_error: RefCell::new(None),
            kept: RefCell::new(Vec::new()),
            real: RefCell::new(None),
            patches: RefCell::new(Vec::new()),
            patch_refused: RefCell::new(None),
            die_after_patch: Cell::new(false),
            fail_patch_save: Cell::new(false),
            refuse_workflow_push: Cell::new(false),
            fail_push: Cell::new(false),
            fail_commit: Cell::new(false),
            fail_take_main: Cell::new(false),
            merge_main: RefCell::new(MergeMain::UpToDate),
            conflict_probe_error: RefCell::new(None),
            merge_main_after: Cell::new(0),
            main_merges: RefCell::new(HashMap::new()),
            renumber: RefCell::new(Vec::new()),
            renumber_calls: Cell::new(0),
            renumber_commits: RefCell::new(Vec::new()),
            removed: RefCell::new(Vec::new()),
            jobs: jobs::Jobs::default(),
            fail_remove: Cell::new(false),
            fail_merge: Cell::new(false),
            real_merge: RefCell::new(None),
            fail_diff_stat: Cell::new(false),
            worktree_diff: RefCell::new(String::new()),
            worktrees: Cell::new(0),
            fresh: Cell::new(0),
            existing: RefCell::new(Vec::new()),
            made: Cell::new(0),
            deleted: RefCell::new(Vec::new()),
            unchanged: Cell::new(0),
            changed_paths: RefCell::new(Vec::new()),
            fail_changed_paths: Cell::new(false),
            already_on_main: RefCell::new(None),
            barred: RefCell::new(None),
            read_paths: RefCell::new(Vec::new()),
            branch_lines: RefCell::new(Vec::new()),
            moved_lines: RefCell::new(Vec::new()),
            lines_between: RefCell::new(None),
            pushed_paths_of: RefCell::new(HashMap::new()),
            workflows: RefCell::new(Vec::new()),
            workflow_files: RefCell::new(Vec::new()),
            workflow_behind: RefCell::new(Vec::new()),
            remote_head: RefCell::new(None),
            rebuild: RefCell::new(None),
            closed_workflows: RefCell::new(Vec::new()),
            closed_held: RefCell::new(Vec::new()),
            parked: RefCell::new(Vec::new()),
            fail_save_parked: Cell::new(false),
            refuse_save_workflows: Cell::new(false),
            not_on_main: RefCell::new(Vec::new()),
            differ_from: RefCell::new(Vec::new()),
            absent_lines: RefCell::new(Vec::new()),
            absent_on_main: RefCell::new(Vec::new()),
            main_dirs: RefCell::new(HashMap::new()),
            main_unreadable: Cell::new(false),
            branch_dirs: RefCell::new(HashMap::new()),
            commit_dirs: RefCell::new(HashMap::new()),
            ancestry_error: RefCell::new(None),
            fail_ancestry: Cell::new(0),
            unread_trees: RefCell::new(Vec::new()),
            fail_wip_tree: Cell::new(false),
            moves_on_ancestor: RefCell::new(None),
            moves_on_changed: RefCell::new(None),
            merging: RefCell::new(None),
            taken: RefCell::new(Vec::new()),
            repair: Cell::new(FakeRepair::Merged),
            merges: RefCell::new(HashMap::new()),
            markers: RefCell::new(Vec::new()),
            marker_commits: RefCell::new(HashMap::new()),
            by_hand: RefCell::new(Vec::new()),
            missing: RefCell::new(Vec::new()),
            scratched: RefCell::new(Vec::new()),
            scratch_standing: RefCell::new(Vec::new()),
            scratch_removed: RefCell::new(Vec::new()),
            scratch_gone: Cell::new(false),
            on_scratch: RefCell::new(None),
            vanishing: RefCell::new(Vec::new()),
            named_saved_missing: RefCell::new(Vec::new()),
            named_saved_bodies: RefCell::new(Vec::new()),
            started_on: RefCell::new(Vec::new()),
            tracking: RefCell::new(HashMap::new()),
            conflicted: RefCell::new(HashMap::new()),
            uncommitted: RefCell::new(Vec::new()),
            saved_paths: RefCell::new(HashMap::new()),
            closed: RefCell::new(HashMap::new()),
            fail_save: Cell::new(false),
            saves: Cell::new(0),
            fail_state: Cell::new(false),
            fail_unused_save: Cell::new(false),
            fail_after_delete: Cell::new(false),
            remerge: RefCell::new(None),
            follow_up: RefCell::new(Vec::new()),
            diff_stat: RefCell::new(
                "3 files changed, 40 insertions(+), 2 deletions(-)".to_string(),
            ),
            locate: RefCell::new(None),
            located_starts: RefCell::new(Vec::new()),
            kept_save: RefCell::new(None),
            restored: RefCell::new(Vec::new()),
            unused_save: RefCell::new(None),
            branches: RefCell::new(HashMap::new()),
            saved_workflows: RefCell::new(HashMap::new()),
            #[cfg(test)]
            on_push_saved: RefCell::new(None),
            trees: RefCell::new(HashMap::new()),
            merge_base: RefCell::new(Some(CommitSha(BASE.to_string()))),
            main_head: RefCell::new(CommitSha(BASE.to_string())),
            branch_diffs: RefCell::new(HashMap::new()),
            branch_adds: RefCell::new(Vec::new()),
            dirty: Cell::new(None),
            edit_at_reset_keep: Cell::new(false),
            head_fails_after_reset_keep: Cell::new(0),
            head_moves_after_reset_keep: RefCell::new(None),
            strays: RefCell::new(Vec::new()),
            discards: RefCell::new(Vec::new()),
            fail_discard: Cell::new(false),
        }
    }

    /// Run `hook` with the branch at the start of each `push_saved`.
    #[cfg(test)]
    pub(crate) fn on_push_saved(&self, hook: impl Fn(&str) + 'static) {
        *self.on_push_saved.borrow_mut() = Some(Box::new(hook));
    }

    /// The head `push_saved` left on the remote branch `branch`, if any.
    #[cfg(test)]
    pub(crate) fn remote_branch(&self, branch: &str) -> Option<CommitSha> {
        self.branches.borrow().get(branch).cloned()
    }

    /// Every later `commit_patch` answers that the patch does not apply.
    pub fn refuse_patch(&self, reason: &str) {
        *self.patch_refused.borrow_mut() = Some(reason.to_string());
    }

    /// The next `commit_patch` makes its commit and then fails, as when the
    /// pass dies right after it.
    pub fn die_after_next_patch(&self) {
        self.die_after_patch.set(true);
    }

    /// The first `save_wip` after the next `commit_patch` fails.
    pub fn fail_wip_save_after_patch(&self) {
        self.fail_patch_save.set(true);
    }

    /// The message of every commit `commit` and `commit_patch` made, oldest
    /// first.
    pub fn commit_messages(&self) -> Vec<String> {
        self.commit_messages.borrow().clone()
    }

    /// Every commit `save_wip` pushed to the wip ref, oldest first.
    pub fn wip_saves(&self) -> Vec<CommitSha> {
        self.saved.borrow().clone()
    }

    /// Leave a repair copy. Only an unchanged copy yard recorded may be
    /// moved aside; edited and user-owned files still prevent a clean repair.
    pub fn leave_repair_copy(&self, path: &str, unchanged_owned: bool) {
        self.repair_copies
            .borrow_mut()
            .push((path.to_string(), unchanged_owned));
    }

    /// The saved work retained outside the worktree after a repair.
    pub fn set_aside_copies(&self) -> Vec<String> {
        self.aside_copies.borrow().clone()
    }

    /// A real checkout whose state, tree, diff and WIP save the fake reads
    /// through live git, so a job's files are seen as live git sees them.
    pub fn use_real_worktree(&self, git: super::live::LiveGit, worktree: Worktree) {
        *self.real.borrow_mut() = Some((git, worktree));
    }

    /// Leave `paths` in the worktree for the next `discard_strays` to find,
    /// as a reviewer that wrote files does.
    pub fn set_strays(&self, paths: &[&str]) {
        *self.strays.borrow_mut() = paths.iter().map(|path| path.to_string()).collect();
    }

    /// Each `discard_strays` that found something: the head it reset to and
    /// the paths it found.
    pub fn discards(&self) -> Vec<(CommitSha, Vec<String>)> {
        self.discards.borrow().clone()
    }

    /// Make the next `discard_strays` fail, leaving the strays in place.
    pub fn fail_next_discard(&self) {
        self.fail_discard.set(true);
    }

    /// Make the next `save_wip` fail.
    pub fn fail_next_wip_save(&self) {
        self.fail_wip.set(1);
    }

    /// Make the next `count` calls of `save_wip` fail.
    pub fn fail_next_wip_saves(&self, count: u32) {
        self.fail_wip.set(count);
    }

    /// Keep each save `save_wip` refuses from now on, as yardd's host does.
    pub fn keep_refused_saves(&self) {
        self.keeps_refused.set(true);
    }

    /// Make each save `fail_next_wip_saves` fails say `message`.
    pub fn fail_wip_saves_with(&self, message: &str) {
        *self.wip_error.borrow_mut() = Some(message.to_string());
    }

    /// The kept saves in yardd's clone: each branch and its commit.
    pub fn kept_saves(&self) -> Vec<(String, CommitSha)> {
        self.kept.borrow().clone()
    }

    /// Make the next `push` fail as GitHub refuses a push that updates the
    /// workflow from a token without `workflows`.
    pub fn refuse_next_push_for_workflows(&self) {
        self.refuse_workflow_push.set(true);
    }

    /// Make the next `push` fail as a network error does: nothing is pushed
    /// and the branch is not moved.
    pub fn fail_next_push(&self) {
        self.fail_push.set(true);
    }

    /// Make the next `commit` fail, as a hook that refuses it.
    pub fn fail_next_commit(&self) {
        self.fail_commit.set(true);
    }

    /// Make the next `take_main` fail, as a pass that stops there.
    pub fn fail_next_take_main(&self) {
        self.fail_take_main.set(true);
    }

    /// What `state` names as uncommitted from now on.
    pub fn set_uncommitted(&self, paths: &[&str]) {
        *self.uncommitted.borrow_mut() = paths.iter().map(|path| path.to_string()).collect();
    }

    /// The uncommitted paths the ticket's latest save held.
    pub fn saved_paths(&self, ticket: TicketId) -> Vec<String> {
        self.saved_paths
            .borrow()
            .get(&ticket)
            .cloned()
            .unwrap_or_default()
    }

    /// Make the next `save_closed` fail, as a refused push.
    pub fn fail_next_save(&self) {
        self.fail_save.set(true);
    }

    /// Make the next pre-job WIP tree snapshot fail.
    pub fn fail_next_wip_tree(&self) {
        self.fail_wip_tree.set(true);
    }

    /// Make the next `state` fail, as a worktree git cannot read.
    pub fn fail_next_state(&self) {
        self.fail_state.set(true);
    }

    /// Make the next `unused_save` fail, as a fetch of the wip ref that fails.
    pub fn fail_next_unused_save(&self) {
        self.fail_unused_save.set(true);
    }

    /// Make the next `delete_branch` delete the branch and its wip ref, then
    /// fail, as a process that stopped before it recorded the delete.
    pub fn fail_next_delete_after_deleting(&self) {
        self.fail_after_delete.set(true);
    }

    /// How many times a close tried to save a worktree.
    pub fn save_attempts(&self) -> u32 {
        self.saves.get()
    }

    /// The commit saved under the ticket's closed ref, while it lives.
    pub fn closed(&self, ticket: TicketId) -> Option<CommitSha> {
        self.closed.borrow().get(&ticket).cloned()
    }

    /// Whether the ticket has a worktree now.
    pub fn has_worktree(&self, ticket: TicketId) -> bool {
        self.existing.borrow().contains(&ticket)
    }

    /// Make `worktree_on` find no remote branch `branch`.
    pub fn remove_remote_branch(&self, branch: &str) {
        self.missing.borrow_mut().push(branch.to_string());
    }

    /// Delete the remote branch `branch` as `worktree_on` first finds it: the
    /// worktree is made, and the next `worktree_on` finds no branch and a
    /// push to it fails with [`PortError::BranchMissing`].
    pub fn remove_remote_branch_after_claim(&self, branch: &str) {
        self.vanishing.borrow_mut().push(branch.to_string());
    }

    /// Every commit a `scratch_checkout` was made of, oldest first.
    pub fn scratched(&self) -> Vec<CommitSha> {
        self.scratched.borrow().clone()
    }

    /// Whether `ticket`'s scratch checkout stands: made and not removed since.
    pub fn scratch_stands(&self, ticket: TicketId) -> bool {
        self.scratch_standing.borrow().contains(&ticket)
    }

    /// Run `hook` at each `scratch_checkout`, so a test can see what came before it.
    pub fn on_scratch(&self, hook: impl Fn() + Send + 'static) {
        *self.on_scratch.borrow_mut() = Some(Box::new(hook));
    }

    /// From now on `scratch_checkout` finds no commit on the remote.
    pub fn lose_scratch(&self) {
        self.scratch_gone.set(true);
    }

    /// Set the saved refs a build is told have expired.
    pub fn set_named_saved_missing(&self, refs: Vec<String>) {
        *self.named_saved_missing.borrow_mut() = refs;
    }

    /// Ticket bodies sent to the saved-ref preflight.
    pub fn named_saved_bodies(&self) -> Vec<String> {
        self.named_saved_bodies.borrow().clone()
    }

    /// The remote branch each `worktree_on` started a worktree from.
    pub fn started_on(&self) -> Vec<String> {
        self.started_on.borrow().clone()
    }

    /// Every remote branch deleted so far, oldest first.
    pub fn deleted_branches(&self) -> Vec<String> {
        self.deleted.borrow().clone()
    }

    /// From now on `changed` says what the worktree holds, as live git
    /// does: clean now and after each commit, changed after
    /// [`FakeGit::touch`].
    pub fn track_changes(&self) {
        self.dirty.set(Some(false));
    }

    /// Change a file in the worktree, as a job does, once
    /// [`FakeGit::track_changes`] is on.
    pub fn touch(&self) {
        self.dirty.set(Some(true));
    }

    /// Make the next `reset_keep` find an edit made since the last `changed`,
    /// which live git refuses to overwrite.
    pub fn edit_before_reset_keep(&self) {
        self.edit_at_reset_keep.set(true);
    }

    /// Move the head to `head` right after the next `reset_keep`, as a commit
    /// made by someone else before the head is read again.
    pub fn move_head_after_reset_keep(&self, head: &CommitSha) {
        *self.head_moves_after_reset_keep.borrow_mut() = Some(head.clone());
    }

    /// Make the head read right after the next `reset_keep` fail, once, as a
    /// worker that went away would.
    pub fn fail_head_after_reset_keep(&self) {
        self.head_fails_after_reset_keep.set(1);
    }

    /// Make the next `changed` say the worktree has nothing to commit, as
    /// after a fix job that refuted every finding.
    pub fn leave_unchanged(&self) {
        self.unchanged.set(1);
    }

    /// Make the next `times` calls to `changed` say the worktree has nothing
    /// to commit; the call after them says it has.
    pub fn leave_unchanged_for(&self, times: u32) {
        self.unchanged.set(times);
    }

    /// The workflows a kept save still changes when handed back.
    pub fn set_saved_workflows(&self, saved: CommitSha, files: Vec<WorkflowFile>) {
        self.saved_workflows.borrow_mut().insert(saved, files);
    }

    /// What `workflow_files` returns from now on.
    pub fn set_workflow_files(&self, files: &[WorkflowFile]) {
        *self.workflow_files.borrow_mut() = files.to_vec();
    }

    /// The workflow paths main changed after the branch forked and the
    /// branch never touched, from now on (`WorkflowFiles::behind`).
    pub fn set_workflow_behind(&self, paths: &[&str]) {
        *self.workflow_behind.borrow_mut() = paths.iter().map(|path| path.to_string()).collect();
    }

    /// The remote branch's head `workflow_files` reads from now on; `None`
    /// for a branch not on the remote.
    pub fn set_remote_head(&self, head: Option<&str>) {
        *self.remote_head.borrow_mut() = head.map(|head| CommitSha(head.to_string()));
    }

    /// The next push rebuilds the head as `commit` on the remote head, as
    /// the live push does with a head that rewrote the pushed one: the
    /// branch moves to `commit`, and `commit` is what is pushed.
    pub fn rebuild_next_push(&self, commit: CommitSha) {
        *self.rebuild.borrow_mut() = Some(commit);
    }

    /// The workflow paths a close's saved commit changes from now on.
    pub fn set_closed_workflows(&self, paths: &[&str]) {
        *self.closed_workflows.borrow_mut() = paths.iter().map(|path| path.to_string()).collect();
    }

    /// A holder of `workflows` pushed the close's commit, holding `paths`,
    /// to the closed ref: GitHub accepts a later save of the same change.
    pub fn push_closed_by_hand(&self, ticket: TicketId, paths: &[&str]) {
        self.closed_held
            .borrow_mut()
            .extend(paths.iter().map(|path| path.to_string()));
        self.closed
            .borrow_mut()
            .insert(ticket, CommitSha(format!("saved-{ticket}")));
    }

    /// Make the next `save_closed` fail as GitHub refuses a workflow change
    /// the compare did not see.
    pub fn refuse_next_save_for_workflows(&self) {
        self.refuse_save_workflows.set(true);
    }

    /// Make the next `save_parked` fail.
    pub fn fail_next_save_parked(&self) {
        self.fail_save_parked.set(true);
    }

    /// The parked refs in yardd's clone: each branch and its head.
    pub fn parked(&self) -> Vec<(String, CommitSha)> {
        self.parked.borrow().clone()
    }

    /// What `workflows` returns from now on: the text of each workflow file.
    pub fn set_workflows(&self, texts: &[&str]) {
        *self.workflows.borrow_mut() = texts.iter().map(|text| text.to_string()).collect();
    }

    /// Paths `on_main` leaves out and `exists_on_base` denies from now on,
    /// as files main does not have.
    pub fn set_not_on_main(&self, paths: &[&str]) {
        *self.not_on_main.borrow_mut() = paths.iter().map(|path| path.to_string()).collect();
    }

    /// What `differ_from` names from now on: the changed files that are
    /// not the commit's copy.
    pub fn set_differ_from(&self, paths: &[&str]) {
        *self.differ_from.borrow_mut() = paths.iter().map(|path| path.to_string()).collect();
    }

    /// Lines `has_line` finds in no file from now on, compared trimmed.
    pub fn set_absent_lines(&self, lines: &[&str]) {
        *self.absent_lines.borrow_mut() =
            lines.iter().map(|line| line.trim().to_string()).collect();
    }

    /// Quotes `main_holds` finds in no file at main from now on, compared
    /// trimmed.
    pub fn set_absent_on_main(&self, quotes: &[&str]) {
        *self.absent_on_main.borrow_mut() = quotes
            .iter()
            .map(|quote| quote.trim().to_string())
            .collect();
    }

    /// What `branch_lines` returns from now on: `(path, added, deleted)`.
    pub fn set_branch_lines(&self, files: &[(&str, u32, u32)]) {
        *self.branch_lines.borrow_mut() = files
            .iter()
            .map(|(path, added, deleted)| FileLines {
                path: path.to_string(),
                added: *added,
                deleted: *deleted,
            })
            .collect();
    }

    /// What `moved_lines` returns from now on: `(path, removed, added)`, the
    /// counts of lines named `moved line 0`, `moved line 1`, ... so the
    /// removals of one file match the additions of another.
    pub fn set_moved_lines(&self, files: &[(&str, u32, u32)]) {
        *self.moved_lines.borrow_mut() = files
            .iter()
            .map(|(path, removed, added)| MovedLines {
                path: path.to_string(),
                removed: (0..*removed).map(|n| format!("moved line {n}")).collect(),
                added: (0..*added).map(|n| format!("moved line {n}")).collect(),
            })
            .collect();
    }

    /// What `lines_between` returns from now on, for any two commits:
    /// `(path, added, deleted)`.
    pub fn set_lines_between(&self, files: &[(&str, u32, u32)]) {
        *self.lines_between.borrow_mut() = Some(
            files
                .iter()
                .map(|(path, added, deleted)| FileLines {
                    path: path.to_string(),
                    added: *added,
                    deleted: *deleted,
                })
                .collect(),
        );
    }

    /// The files `main_dir` reads in `dir` from now on, as name and text.
    pub fn set_main_dir(&self, dir: &str, files: &[(&str, &str)]) {
        self.main_dirs
            .borrow_mut()
            .insert(dir.to_string(), dir_files(files));
    }

    /// Whether `main_dir` fails from now on, as an unreadable base does.
    pub fn set_main_unreadable(&self, unreadable: bool) {
        self.main_unreadable.set(unreadable);
    }

    /// The files `dir_at` reads in `dir` at any commit from now on.
    pub fn set_branch_dir(&self, dir: &str, files: &[(&str, &str)]) {
        self.branch_dirs
            .borrow_mut()
            .insert(dir.to_string(), dir_files(files));
    }

    /// The files `dir_at` reads in `dir` at `commit` from now on, whatever
    /// `set_branch_dir` says of the other commits.
    pub fn set_dir_at(&self, commit: &CommitSha, dir: &str, files: &[(&str, &str)]) {
        self.commit_dirs
            .borrow_mut()
            .insert((commit.0.clone(), dir.to_string()), dir_files(files));
    }

    /// What `already_on_main` returns from now on: `Some` when main carries
    /// the branch's change already.
    pub fn set_already_on_main(&self, on_main: Option<OnMain>) {
        *self.already_on_main.borrow_mut() = on_main;
    }

    /// Make the next changed-path read fail, as a failed main fetch does.
    pub fn fail_next_changed_paths(&self) {
        self.fail_changed_paths.set(true);
    }

    /// What `changed_paths` returns from now on: the files the branch changes
    /// against main.
    pub fn set_changed_paths(&self, paths: &[&str]) {
        *self.changed_paths.borrow_mut() = paths.iter().map(|path| path.to_string()).collect();
    }

    /// Move main past what `merge_base` answers.
    pub fn set_main_head(&self, commit: CommitSha) {
        *self.main_head.borrow_mut() = commit;
    }

    /// Make `pushed_paths`, `merge_base` and `tree` fail on `path`.
    pub fn bar_path(&self, path: &std::path::Path) {
        *self.barred.borrow_mut() = Some(path.to_path_buf());
    }

    /// The worktree path each `pushed_paths`, `merge_base` and `tree` call got.
    pub fn read_paths(&self) -> Vec<std::path::PathBuf> {
        self.read_paths.borrow().clone()
    }

    fn read_on(&self, worktree: &Worktree) -> Result<(), PortError> {
        self.read_paths.borrow_mut().push(worktree.path.clone());
        if self.barred.borrow().as_deref() == Some(worktree.path.as_path()) {
            return Err(PortError::Failed {
                port: "git",
                message: format!("{} is not a worktree here", worktree.path.display()),
            });
        }
        Ok(())
    }

    /// What `pushed_paths` returns for the source `commit` from now on.
    pub fn set_pushed_paths_of(&self, commit: &CommitSha, paths: &[&str]) {
        let paths = paths.iter().map(|path| path.to_string()).collect();
        self.pushed_paths_of
            .borrow_mut()
            .insert(commit.0.clone(), paths);
    }

    /// What `merge_main` returns from now on. The default is `UpToDate`. A
    /// `Merged` commit becomes the branch head; once it is, merging again is
    /// `UpToDate`.
    /// The next `renumber_migrations` that finds the head a merge of main
    /// amends it as a new commit with `renumbers`, once.
    pub fn set_renumber(&self, renumbers: Vec<Renumber>) {
        *self.renumber.borrow_mut() = renumbers;
    }

    /// Make `commit` the head in place of `merge`, the head merge it
    /// amends: a merge with the same parents.
    fn amend_merge(&self, merge: &CommitSha, commit: &CommitSha) {
        let onto = self.main_merges.borrow().get(merge).cloned();
        if let Some(onto) = onto {
            self.main_merges.borrow_mut().insert(commit.clone(), onto);
        }
        let parents = self.merges.borrow().get(merge).cloned();
        if let Some(parents) = parents {
            self.merges.borrow_mut().insert(commit.clone(), parents);
        }
        if self.by_hand.borrow().contains(merge) {
            self.by_hand.borrow_mut().push(commit.clone());
        }
        *self.head.borrow_mut() = Some(commit.clone());
    }

    /// How many times `renumber_migrations` was called.
    pub fn renumber_calls(&self) -> u32 {
        self.renumber_calls.get()
    }

    /// Fail the next conflict probe without changing the worktree.
    pub fn fail_next_conflict_probe(&self, error: PortError) {
        *self.conflict_probe_error.borrow_mut() = Some(error);
    }

    pub fn set_merge_main(&self, result: MergeMain) {
        *self.merge_main.borrow_mut() = result;
    }

    /// As [`FakeGit::set_merge_main`], once `calls` more `merge_main` calls
    /// have found main in the branch: main moves on after them, as after a
    /// claim.
    pub fn set_merge_main_after(&self, calls: u32, result: MergeMain) {
        self.merge_main_after.set(calls);
        self.set_merge_main(result);
    }

    /// What the job sent a conflicted merge leaves in the worktree. The
    /// default is [`FakeRepair::Merged`].
    pub fn set_repair(&self, repair: FakeRepair) {
        self.repair.set(repair);
    }

    /// What the resolution of every merge a job finishes from now on shows:
    /// the remerge diff's files, the binary conflicted files and the changes
    /// the merge undid.
    pub fn set_remerge(&self, remerged: Vec<Remerged>, binary: &[&str], undone: Vec<Undone>) {
        let binary = binary.iter().map(|file| file.to_string()).collect();
        *self.remerge.borrow_mut() = Some((remerged, binary, undone));
    }

    /// Make the merge `commit` one git makes clean: no resolution.
    pub fn forget_conflict(&self, commit: &CommitSha) {
        self.conflicted.borrow_mut().remove(commit);
    }

    /// The files `follow_up` shows from now on.
    pub fn set_follow_up(&self, files: Vec<Remerged>) {
        *self.follow_up.borrow_mut() = files;
    }

    /// The diff `follow_up` gives up to `commit` from now on, from any
    /// start: the PR's diff at that head, for an approval's carry-over.
    pub fn set_branch_diff(&self, commit: &CommitSha, diff: &str) {
        self.branch_diffs
            .borrow_mut()
            .insert(commit.clone(), diff.to_string());
    }

    /// What `diff_stat` returns from now on.
    pub fn set_diff_stat(&self, stat: &str) {
        *self.diff_stat.borrow_mut() = stat.to_string();
    }

    /// What `worktree_diff` returns from now on. Empty by default.
    pub fn set_worktree_diff(&self, diff: &str) {
        *self.worktree_diff.borrow_mut() = diff.to_string();
    }

    /// Whether a conflicted merge is in progress in the worktree.
    pub fn merging(&self) -> bool {
        self.merging.borrow().is_some()
    }

    /// The paths `take_main` resolved to main's copy, in order.
    pub fn taken(&self) -> Vec<String> {
        self.taken.borrow().clone()
    }

    /// Move the branch head with no record of it, as a pass that died after
    /// a commit and before its event leaves it.
    pub fn set_head(&self, head: CommitSha) {
        *self.head.borrow_mut() = Some(head);
    }

    /// Move the branch head to `head` while the `call`th `is_ancestor` from
    /// now (1 is the next) runs, as a commit made during its fetch would.
    pub fn move_head_on_ancestor(&self, call: u32, head: CommitSha) {
        *self.moves_on_ancestor.borrow_mut() = Some((call, head));
    }

    /// Move the branch head to `head` while the `call`th `changed` from now
    /// (1 is the next) runs, as a commit made just after the head was read
    /// would.
    pub fn move_head_on_changed(&self, call: u32, head: CommitSha) {
        *self.moves_on_changed.borrow_mut() = Some((call, head));
    }

    /// Merge main onto the branch head as `commit` with no record of it, as
    /// a pass that died after the merge commit, or a role resolving a
    /// conflict by hand, leaves it.
    pub fn merge_main_by_hand(&self, commit: CommitSha) {
        let onto = self.branch_head();
        self.parents
            .borrow_mut()
            .insert(commit.clone(), onto.clone());
        self.main_merges.borrow_mut().insert(commit.clone(), onto);
        self.set_head(commit);
    }

    /// As [`FakeGit::merge_main_by_hand`], with a tree git's own merge of
    /// the parents does not give: a conflict a role resolved by hand.
    pub fn resolve_merge_by_hand(&self, commit: CommitSha) {
        self.by_hand.borrow_mut().push(commit.clone());
        self.merge_main_by_hand(commit);
    }

    /// Every worktree removed so far, oldest first.
    pub fn removed(&self) -> Vec<Worktree> {
        self.removed.borrow().clone()
    }

    /// Make the next `remove_worktree` fail, as a crash partway would.
    pub fn fail_next_remove(&self) {
        self.fail_remove.set(true);
    }

    pub fn fail_next_merge_main(&self) {
        self.fail_merge.set(true);
    }

    /// Have every `merge_main` also run live git's `merge_main` in `worktree`,
    /// a real checkout: an error it returns (git refusing for the checkout's
    /// own files, [`PortError::MergeBlocked`]) is this one's, and what it
    /// returns otherwise is dropped, the scripted result standing in for it.
    pub fn merge_main_in(&self, git: super::live::LiveGit, worktree: Worktree) {
        *self.real_merge.borrow_mut() = Some((git, worktree));
    }

    /// The next `diff_stat` fails, as when the worker is gone.
    pub fn fail_next_diff_stat(&self) {
        self.fail_diff_stat.set(true);
    }

    /// Make the next `locate` answer `located`, as a runner that cannot use
    /// the recorded worktree. A `Rerooted` worktree's head is its commit.
    pub fn locate_next(&self, located: Located) {
        *self.locate.borrow_mut() = Some(located);
    }

    /// Whether each `locate` started from the wip ref (`Start::Wip`), in order.
    pub fn located_from_saved(&self) -> Vec<bool> {
        let starts = self.located_starts.borrow();
        starts.iter().map(|start| *start == Start::Wip).collect()
    }

    /// The `start` each `locate` was called with, in order.
    pub fn located_starts(&self) -> Vec<Start> {
        self.located_starts.borrow().clone()
    }

    /// A save kept aside, as a reroot at a step of yardd's leaves it.
    pub fn keep_save(&self, save: CommitSha) {
        *self.kept_save.borrow_mut() = Some(save);
    }

    /// Each save `restore_saved` laid over the worktree, in order.
    pub fn restored(&self) -> Vec<CommitSha> {
        self.restored.borrow().clone()
    }

    /// What `unused_save` answers from now on.
    pub fn set_unused_save(&self, save: Option<CommitSha>) {
        *self.unused_save.borrow_mut() = save;
    }

    /// How many times `worktree` was called: each returns the ticket's one
    /// worktree, made or found.
    pub fn worktree_calls(&self) -> u32 {
        self.worktrees.get()
    }

    /// How many times `fresh_worktree` was called, each counted by
    /// [`FakeGit::worktree_calls`] too.
    pub fn fresh_worktree_calls(&self) -> u32 {
        self.fresh.get()
    }

    /// How many worktrees `worktree` made, as opposed to found: a ticket's
    /// second call finds the first's unless `remove_worktree` came between.
    pub fn worktrees_made(&self) -> u32 {
        self.made.get()
    }

    /// Whether the worktree has anything to commit, as `changed` says it.
    fn changed_now(&self) -> bool {
        let merging = self.merging.borrow().clone();
        if let Some((head, main, paths)) = merging {
            let repair = self.repair.get();
            if repair == FakeRepair::NoCommit {
                return true;
            }
            if repair == FakeRepair::Plain {
                let commit = self.new_commit();
                self.parents.borrow_mut().insert(commit.clone(), head);
                *self.head.borrow_mut() = Some(commit);
                *self.merging.borrow_mut() = None;
                return false;
            }
            let merged = match repair {
                FakeRepair::NewerMain => {
                    let newer = CommitSha(format!("{main}+1"));
                    self.parents
                        .borrow_mut()
                        .insert(newer.clone(), main.clone());
                    // In main's history, its own history holding `main`.
                    self.main_merges
                        .borrow_mut()
                        .insert(newer.clone(), main.clone());
                    newer
                }
                FakeRepair::NewerMainOffMain => {
                    let newer = CommitSha(format!("{main}+1"));
                    self.parents
                        .borrow_mut()
                        .insert(newer.clone(), main.clone());
                    newer
                }
                FakeRepair::OlderMain => {
                    let older = CommitSha(format!("{main}-1"));
                    self.parents
                        .borrow_mut()
                        .insert(main.clone(), older.clone());
                    older
                }
                _ => main,
            };
            let merge = self.new_commit();
            self.parents
                .borrow_mut()
                .insert(merge.clone(), head.clone());
            self.merges
                .borrow_mut()
                .insert(merge.clone(), vec![head, merged]);
            self.conflicted
                .borrow_mut()
                .insert(merge.clone(), paths.clone());
            *self.head.borrow_mut() = Some(merge.clone());
            *self.merging.borrow_mut() = None;
            // A repaired merge of main brings main's workflow files too.
            self.workflow_behind.borrow_mut().clear();
            if repair == FakeRepair::Markers {
                self.marker_commits
                    .borrow_mut()
                    .insert(merge, paths.clone());
                *self.markers.borrow_mut() = paths;
            }
            return false;
        }
        let left = self.unchanged.get();
        self.unchanged.set(left.saturating_sub(1));
        left == 0
    }

    /// Every commit pushed so far, oldest first.
    pub fn pushed(&self) -> Vec<CommitSha> {
        self.pushed.borrow().clone()
    }

    /// Put a commit on the branch from outside, as someone pushing to it
    /// would: its parent is the branch's head, and the worktree does not
    /// have it.
    pub fn commit_from_outside(&self) -> CommitSha {
        let parent = self.branch_head();
        let commit = self.new_commit();
        self.parents.borrow_mut().insert(commit.clone(), parent);
        commit
    }

    /// Whether the branch's history holds the main a `merge_main` would
    /// merge: the `Merged` commit itself, or a merge whose second parent is
    /// the `Conflict`'s main or a later main ([`FakeRepair::NewerMain`]).
    fn holds_main(&self, merge: &MergeMain) -> bool {
        let (parents, merges) = (self.parents.borrow(), self.merges.borrow());
        let later = self.main_merges.borrow();
        let mut at = self.head.borrow().clone();
        while let Some(commit) = at {
            let held = match merge {
                MergeMain::Merged(merged) => &commit == merged,
                MergeMain::Conflict { main, .. } => merges
                    .get(&commit)
                    .and_then(|parents| parents.get(1))
                    .is_some_and(|second| {
                        second == main
                            || later.get(second) == Some(main)
                            || parents.get(second) == Some(main)
                    }),
                MergeMain::UpToDate => true,
            };
            if held {
                return true;
            }
            at = parents.get(&commit).cloned();
        }
        false
    }

    fn branch_head(&self) -> CommitSha {
        self.head
            .borrow()
            .clone()
            .unwrap_or_else(|| CommitSha(BASE.to_string()))
    }

    fn new_commit(&self) -> CommitSha {
        self.commits.set(self.commits.get() + 1);
        CommitSha(format!("c{}", self.commits.get()))
    }
}

impl Default for FakeGit {
    fn default() -> FakeGit {
        FakeGit::new()
    }
}

impl Git for FakeGit {
    fn fetch_named_saved(
        &self,
        _worktree: &Worktree,
        body: &str,
    ) -> Result<Vec<String>, PortError> {
        self.named_saved_bodies.borrow_mut().push(body.to_string());
        Ok(self.named_saved_missing.borrow().clone())
    }
    fn job_worktree_path(&self, repo: &str, job: i64) -> Result<PathBuf, PortError> {
        self.job_dir(repo, job)
    }

    fn job_worktree(&self, repo: &str, job: i64, _base: &str) -> Result<Worktree, PortError> {
        self.fake_job_worktree(repo, job)
    }

    fn push_job(
        &self,
        repo: &str,
        job: i64,
        _base: &str,
        _message: &str,
    ) -> Result<super::JobPush, PortError> {
        self.fake_push_job(repo, job)
    }

    fn remove_job_worktree(&self, repo: &str, job: i64) -> Result<(), PortError> {
        self.fake_remove_job_worktree(repo, job)
    }

    fn check_saved(
        &self,
        _repo: &str,
        ticket: TicketId,
        saved: &CommitSha,
        branch: &str,
    ) -> Result<(), PortError> {
        if self.branches.borrow().get(branch) == Some(saved) {
            return Ok(());
        }
        let files = self.saved_workflows.borrow();
        super::saved_workflow_refusal(
            ticket,
            saved,
            branch,
            files.get(saved).map(Vec::as_slice).unwrap_or_default(),
        )
    }

    fn push_saved(
        &self,
        _repo: &str,
        _ticket: TicketId,
        saved: &CommitSha,
        branch: &str,
    ) -> Result<bool, PortError> {
        #[cfg(test)]
        if let Some(hook) = &*self.on_push_saved.borrow() {
            hook(branch);
        }
        let mut branches = self.branches.borrow_mut();
        if branches.get(branch) == Some(saved) {
            return Ok(false);
        }
        branches.insert(branch.to_string(), saved.clone());
        Ok(true)
    }

    fn locate(
        &self,
        _repo: &str,
        _ticket: TicketId,
        _recorded: &Worktree,
        _branch: Option<&str>,
        start: &Start,
    ) -> Result<Located, PortError> {
        self.located_starts.borrow_mut().push(start.clone());
        let located = self.locate.borrow_mut().take().unwrap_or(Located::Here);
        if let Located::Rerooted { commit, .. } = &located {
            *self.head.borrow_mut() = Some(commit.clone());
            // The new worktree is clean: a merge in progress stayed behind.
            *self.merging.borrow_mut() = None;
        }
        Ok(located)
    }

    fn restore_saved(&self, _worktree: &Worktree) -> Result<Option<CommitSha>, PortError> {
        let save = self.kept_save.borrow_mut().take();
        if let Some(save) = &save {
            self.restored.borrow_mut().push(save.clone());
        }
        Ok(save)
    }

    fn unused_save(
        &self,
        _repo: &str,
        _ticket: TicketId,
        _head: Option<&CommitSha>,
    ) -> Result<Option<CommitSha>, PortError> {
        if self.fail_unused_save.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "git fetch: connection reset".to_string(),
            });
        }
        Ok(self.unused_save.borrow().clone())
    }

    fn worktree(&self, _repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        self.worktrees.set(self.worktrees.get() + 1);
        let mut existing = self.existing.borrow_mut();
        if !existing.contains(&ticket) {
            existing.push(ticket);
            self.made.set(self.made.get() + 1);
        }
        Ok(located(ticket))
    }

    fn fresh_worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        self.fresh.set(self.fresh.get() + 1);
        self.worktree(repo, ticket)
    }

    fn worktree_on(
        &self,
        _repo: &str,
        ticket: TicketId,
        branch: &str,
    ) -> Result<Option<Worktree>, PortError> {
        if self.missing.borrow().iter().any(|gone| gone == branch) {
            return Ok(None);
        }
        self.started_on.borrow_mut().push(branch.to_string());
        let worktree = located(ticket);
        self.tracking
            .borrow_mut()
            .insert(worktree.branch.clone(), branch.to_string());
        let mut vanishing = self.vanishing.borrow_mut();
        if let Some(at) = vanishing.iter().position(|name| name == branch) {
            vanishing.remove(at);
            self.missing.borrow_mut().push(branch.to_string());
        }
        Ok(Some(worktree))
    }

    fn scratch_checkout(
        &self,
        _repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<Option<Worktree>, PortError> {
        if let Some(hook) = self.on_scratch.borrow().as_ref() {
            hook();
        }
        if self.scratch_gone.get() {
            return Ok(None);
        }
        self.scratched.borrow_mut().push(commit.clone());
        let mut standing = self.scratch_standing.borrow_mut();
        if !standing.contains(&ticket) {
            standing.push(ticket);
        }
        let mut worktree = located(ticket);
        worktree.path = PathBuf::from(format!("{}-check", worktree.path.display()));
        worktree.branch = format!("{}-check", worktree.branch);
        Ok(Some(worktree))
    }

    /// A fake merge reports the conflicts of a finished merge with the same
    /// parents, without changing the worktree.
    fn merge_tree(
        &self,
        _worktree: &Worktree,
        ours: &CommitSha,
        theirs: &CommitSha,
    ) -> Result<MergeTree, PortError> {
        let merges = self.merges.borrow();
        let conflicted = self.conflicted.borrow();
        let paths = merges
            .iter()
            .find_map(|(commit, parents)| {
                (parents.as_slice() == [ours.clone(), theirs.clone()])
                    .then(|| conflicted.get(commit).cloned())
                    .flatten()
            })
            .unwrap_or_default();
        Ok(MergeTree {
            tree: String::new(),
            conflicted: paths,
        })
    }

    /// A merge a job finished from a conflict names its conflicted files; a
    /// merge resolved by hand differs in `by-hand`. Any other commit is clean.
    fn resolution(
        &self,
        _worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Option<Resolution>, PortError> {
        let conflicted = self.conflicted.borrow().get(commit).cloned();
        let by_hand = self.by_hand.borrow().contains(commit);
        let (conflicted, differs) = match (conflicted, by_hand) {
            (Some(files), _) => (files.clone(), files),
            (None, true) => (Vec::new(), vec!["by-hand".to_string()]),
            (None, false) => return Ok(None),
        };
        let diff = format!("(the fake diff of {commit})");
        let subjects = differs
            .iter()
            .map(|file| (file.clone(), Vec::new()))
            .collect();
        let (remerged, binary, undone) = match self.remerge.borrow().clone() {
            Some(shape) if !conflicted.is_empty() => shape,
            _ => {
                let remerged = conflicted
                    .iter()
                    .map(|path| Remerged {
                        path: path.clone(),
                        conflicted: true,
                        ..Remerged::default()
                    })
                    .chain(by_hand.then(|| Remerged {
                        path: "by-hand".to_string(),
                        conflicted: true,
                        added: 1,
                        removed: 1,
                    }))
                    .collect();
                (remerged, Vec::new(), Vec::new())
            }
        };
        Ok(Some(Resolution {
            conflicted,
            differs,
            diff,
            subjects,
            remerged,
            binary,
            undone,
        }))
    }

    fn follow_up(
        &self,
        _worktree: &Worktree,
        merge: &CommitSha,
        head: &CommitSha,
    ) -> Result<FollowUp, PortError> {
        Ok(FollowUp {
            files: self.follow_up.borrow().clone(),
            diff: match self.branch_diffs.borrow().get(head) {
                Some(diff) => diff.clone(),
                None => format!("(the fake follow-up of {merge}..{head})"),
            },
            commits: {
                let parents = self.parents.borrow();
                let mut commits = Vec::new();
                let mut at = head.clone();
                while &at != merge {
                    commits.push(at.clone());
                    match parents.get(&at) {
                        Some(parent) => at = parent.clone(),
                        None => break,
                    }
                }
                commits.reverse();
                commits
            },
        })
    }

    fn diff_stat(&self, _worktree: &Worktree) -> Result<String, PortError> {
        if self.fail_diff_stat.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "diff_stat failed".to_string(),
            });
        }
        Ok(self.diff_stat.borrow().clone())
    }

    /// The fake keeps no file contents: one line naming what is changed.
    fn uncommitted(&self, _worktree: &Worktree) -> Result<String, PortError> {
        Ok(" M src/lib.rs".to_string())
    }

    fn worktree_diff(&self, _worktree: &Worktree) -> Result<String, PortError> {
        if let Some((git, real)) = self.real.borrow().as_ref() {
            return git.worktree_diff(real);
        }
        Ok(self.worktree_diff.borrow().clone())
    }

    fn branch_lines(&self, _worktree: &Worktree) -> Result<Vec<FileLines>, PortError> {
        Ok(self.branch_lines.borrow().clone())
    }

    fn moved_lines(&self, _worktree: &Worktree) -> Result<Vec<MovedLines>, PortError> {
        Ok(self.moved_lines.borrow().clone())
    }

    fn lines_between(
        &self,
        _worktree: &Worktree,
        _from: &CommitSha,
        _to: &CommitSha,
    ) -> Result<Vec<FileLines>, PortError> {
        self.lines_between
            .borrow()
            .clone()
            .ok_or_else(|| PortError::Failed {
                port: "git",
                message: "the fake was given no fix diff".to_string(),
            })
    }

    fn changed_paths(&self, _worktree: &Worktree) -> Result<Vec<String>, PortError> {
        if self.fail_changed_paths.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "main fetch failed".to_string(),
            });
        }
        Ok(self.changed_paths.borrow().clone())
    }

    fn already_on_main(&self, _worktree: &Worktree) -> Result<Option<OnMain>, PortError> {
        Ok(self.already_on_main.borrow().clone())
    }

    fn differ_from(
        &self,
        _worktree: &Worktree,
        _commit: &CommitSha,
    ) -> Result<Vec<String>, PortError> {
        Ok(self.differ_from.borrow().clone())
    }

    fn pushed_paths(&self, worktree: &Worktree, source: &str) -> Result<Vec<String>, PortError> {
        self.read_on(worktree)?;
        if let Some(paths) = self.pushed_paths_of.borrow().get(source) {
            return Ok(paths.clone());
        }
        Ok(self.changed_paths.borrow().clone())
    }

    fn workflows(&self, _worktree: &Worktree) -> Result<Vec<String>, PortError> {
        Ok(self.workflows.borrow().clone())
    }

    fn workflow_files(&self, _worktree: &Worktree) -> Result<WorkflowFiles, PortError> {
        Ok(WorkflowFiles {
            remote: self.remote_head.borrow().clone(),
            files: self.workflow_files.borrow().clone(),
            behind: self.workflow_behind.borrow().clone(),
        })
    }

    fn on_main(&self, _worktree: &Worktree, paths: &[String]) -> Result<Vec<String>, PortError> {
        let absent = self.not_on_main.borrow();
        Ok(paths
            .iter()
            .filter(|path| !absent.contains(path))
            .cloned()
            .collect())
    }

    fn has_line(
        &self,
        _worktree: &Worktree,
        _commit: &CommitSha,
        _path: &str,
        line: &str,
    ) -> Result<bool, PortError> {
        let line = line.trim();
        Ok(!line.is_empty()
            && !self
                .absent_lines
                .borrow()
                .iter()
                .any(|absent| absent == line))
    }

    fn main_holds(
        &self,
        _worktree: &Worktree,
        path: &str,
        quotes: &[String],
    ) -> Result<bool, PortError> {
        let absent = self.absent_on_main.borrow();
        Ok(!self.not_on_main.borrow().iter().any(|gone| gone == path)
            && quotes
                .iter()
                .all(|quote| !absent.iter().any(|gone| gone == quote.trim())))
    }

    fn base_holds(
        &self,
        _worktree: &Worktree,
        _commit: &CommitSha,
        path: &str,
        lines: &[u32],
        quotes: &[String],
    ) -> Result<bool, PortError> {
        let adds = self.branch_adds.borrow();
        let added = |cited: &str| adds.iter().any(|added| added == cited);
        Ok(self.merge_base.borrow().is_some()
            && !added(path)
            && !lines.iter().any(|line| added(&format!("{path}:{line}")))
            && !quotes.iter().any(|quote| added(quote.trim())))
    }

    fn main_dir(&self, _worktree: &Worktree, dir: &str) -> Result<Vec<DirFile>, PortError> {
        if self.main_unreadable.get() {
            return Err(PortError::Failed {
                port: "git",
                message: "origin/main cannot be read".to_string(),
            });
        }
        Ok(self
            .main_dirs
            .borrow()
            .get(dir)
            .cloned()
            .unwrap_or_default())
    }

    fn dir_at(
        &self,
        _worktree: &Worktree,
        commit: &CommitSha,
        dir: &str,
    ) -> Result<Vec<DirFile>, PortError> {
        let at = self
            .commit_dirs
            .borrow()
            .get(&(commit.0.clone(), dir.to_string()))
            .cloned();
        Ok(at
            .or_else(|| self.branch_dirs.borrow().get(dir).cloned())
            .unwrap_or_default())
    }

    fn exists_on_base(&self, _repo: &str, path: &str) -> Result<bool, PortError> {
        Ok(!self
            .not_on_main
            .borrow()
            .iter()
            .any(|absent| absent == path))
    }

    fn set_aside_saved_copies(&self, _worktree: &Worktree) -> Result<(), PortError> {
        self.repair_copies.borrow_mut().retain(|(path, owned)| {
            if *owned {
                self.aside_copies.borrow_mut().push(path.clone());
            }
            !owned
        });
        Ok(())
    }

    fn changed(&self, _worktree: &Worktree) -> Result<bool, PortError> {
        let mut moves = self.moves_on_changed.borrow_mut();
        if let Some((call, head)) = moves.take() {
            match call {
                1 => self.set_head(head),
                _ => *moves = Some((call - 1, head)),
            }
        }
        drop(moves);
        if let Some(dirty) = self.dirty.get() {
            return Ok(dirty);
        }
        let changed = self.changed_now();
        if !self.repair_copies.borrow().is_empty() {
            // Keep the underlying clean repair clean for the read after its
            // copies are set aside; the copies themselves are the only dirt.
            if !changed {
                self.unchanged.set(self.unchanged.get() + 1);
            }
            return Ok(true);
        }
        Ok(changed)
    }

    fn commit(&self, _worktree: &Worktree, message: &str) -> Result<CommitSha, PortError> {
        if self.fail_commit.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "the pre-commit hook refused the commit".to_string(),
            });
        }
        // Where `changed` would now say false, there is nothing to commit, as
        // live git's `nothing to commit` says. This does not consume the
        // count `changed` reads.
        if self.unchanged.get() > 0 && self.merging.borrow().is_none() {
            return Err(PortError::Failed {
                port: "git",
                message: "nothing to commit, working tree clean".to_string(),
            });
        }
        if self.dirty.get().is_some() {
            self.dirty.set(Some(false));
        }
        self.commit_messages.borrow_mut().push(message.to_string());
        let head = self.new_commit();
        let parent = self.branch_head();
        self.parents
            .borrow_mut()
            .insert(head.clone(), parent.clone());
        // A merge whose every conflict `take_main` resolved commits as the
        // merge of main, as git does with MERGE_HEAD set.
        let merging = self.merging.borrow().clone();
        if let Some((_, main, paths)) = merging {
            let taken = self.taken.borrow();
            if paths.iter().all(|path| taken.contains(path)) {
                self.merges
                    .borrow_mut()
                    .insert(head.clone(), vec![parent, main]);
                self.conflicted.borrow_mut().insert(head.clone(), paths);
                *self.merging.borrow_mut() = None;
                // A resolved merge of main brings main's workflow files too.
                self.workflow_behind.borrow_mut().clear();
            }
        }
        *self.head.borrow_mut() = Some(head.clone());
        Ok(head)
    }

    fn commit_patch(
        &self,
        _worktree: &Worktree,
        patch: &str,
        message: &str,
    ) -> Result<PatchCommit, PortError> {
        if let Some(reason) = self.patch_refused.borrow().as_ref() {
            return Ok(PatchCommit::DoesNotApply(reason.clone()));
        }
        if self.patches.borrow().iter().any(|made| made == patch) {
            return Ok(PatchCommit::AlreadyIn);
        }
        let head = match self.real.borrow().as_ref() {
            Some((git, real)) => match git.commit_patch(real, patch, message)? {
                PatchCommit::Committed(head) => head,
                other => return Ok(other),
            },
            None => self.new_commit(),
        };
        self.patches.borrow_mut().push(patch.to_string());
        self.commit_messages.borrow_mut().push(message.to_string());
        let parent = self.branch_head();
        self.parents.borrow_mut().insert(head.clone(), parent);
        *self.head.borrow_mut() = Some(head.clone());
        if self.fail_patch_save.replace(false) {
            self.fail_wip.set(1);
        }
        if self.die_after_patch.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "the pass died after the commit".to_string(),
            });
        }
        Ok(PatchCommit::Committed(head))
    }

    fn current_head(&self, _worktree: &Worktree) -> Result<CommitSha, PortError> {
        if self.head_fails_after_reset_keep.get() == 2 {
            self.head_fails_after_reset_keep.set(0);
            return Err(PortError::Failed {
                port: "git",
                message: "the worker went away".to_string(),
            });
        }
        // A fresh branch still has the base commit as its HEAD, as a real
        // worktree does. The build records that head before making a commit.
        Ok(self.branch_head())
    }

    /// The head, or the base before the first commit: a fake has no
    /// uncommitted files to save over it. The branch is not pushed.
    fn wip_tree(&self, worktree: &Worktree) -> Result<String, PortError> {
        if self.fail_wip_tree.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "WIP tree snapshot failed".into(),
            });
        }
        if let Some((git, real)) = self.real.borrow().as_ref() {
            return git.wip_tree(real);
        }
        self.tree(worktree, &self.branch_head())
    }

    fn save_wip(&self, _worktree: &Worktree) -> Result<CommitSha, PortError> {
        if self.fail_wip.get() > 0 {
            self.fail_wip.set(self.fail_wip.get() - 1);
            return Err(PortError::Failed {
                port: "git",
                message: self.wip_error.borrow().clone().unwrap_or_else(|| {
                    "refusing to allow a GitHub App to create or update workflow".into()
                }),
            });
        }
        if let Some((git, real)) = self.real.borrow().as_ref() {
            let commit = git.save_wip(real)?;
            self.saved.borrow_mut().push(commit.clone());
            return Ok(commit);
        }
        let head = self.branch_head();
        self.saved.borrow_mut().push(head.clone());
        Ok(head)
    }

    fn keep_refused_save(
        &self,
        _repo: &str,
        ticket: TicketId,
        worktree: &Worktree,
    ) -> Result<CommitSha, PortError> {
        match self.keeps_refused.get() {
            true => {
                let head = self.branch_head();
                let mut kept = self.kept.borrow_mut();
                kept.retain(|(branch, _)| *branch != worktree.branch);
                kept.push((worktree.branch.clone(), head.clone()));
                Ok(head)
            }
            false => Err(PortError::Failed {
                port: "git",
                message: format!("this git adapter cannot keep {ticket}'s save"),
            }),
        }
    }

    fn push(
        &self,
        worktree: &Worktree,
        _own_last_push: Option<&CommitSha>,
    ) -> Result<CommitSha, PortError> {
        if let Some(branch) = self.tracking.borrow().get(&worktree.branch)
            && self.missing.borrow().contains(branch)
        {
            return Err(PortError::BranchMissing {
                port: "git",
                message: format!("the branch `{branch}` is not on the remote"),
            });
        }
        if self.fail_push.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "git push failed: network error".to_string(),
            });
        }
        if self.refuse_workflow_push.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "git push failed: remote: refusing to allow a GitHub App to create or \
                          update workflow `.github/workflows/ci.yml` without `workflows` permission"
                    .to_string(),
            });
        }
        // As GitHub: a new branch whose workflow files differ from main's
        // tip is refused to a token without `workflows`, though its own
        // commits change none (t-1170).
        let behind = self.workflow_behind.borrow();
        if self.remote_head.borrow().is_none()
            && let Some(path) = behind.first()
        {
            return Err(PortError::Failed {
                port: "git",
                message: format!(
                    "git push failed: remote: refusing to allow a GitHub App to create or \
                     update workflow `{path}` without `workflows` permission"
                ),
            });
        }
        drop(behind);
        let mut head = self.head.borrow().clone().ok_or(PortError::Failed {
            port: "git",
            message: "nothing to push: the branch has no commit".to_string(),
        })?;
        if let Some(rebuilt) = self.rebuild.borrow_mut().take() {
            if let Some(remote) = self.remote_head.borrow().clone() {
                self.parents.borrow_mut().insert(rebuilt.clone(), remote);
            }
            head = rebuilt;
        }
        self.pushed.borrow_mut().push(head.clone());
        Ok(head)
    }

    fn move_branch(
        &self,
        _worktree: &Worktree,
        _from: &CommitSha,
        to: &CommitSha,
    ) -> Result<(), PortError> {
        self.set_head(to.clone());
        Ok(())
    }

    /// The remote is at the last push here unless a test set its head.
    fn push_empty(&self, worktree: &Worktree, on: &CommitSha) -> Result<EmptyPush, PortError> {
        let tracked = self.tracking.borrow().get(&worktree.branch).cloned();
        let branch = tracked.unwrap_or_else(|| worktree.branch.clone());
        if self.missing.borrow().contains(&branch) {
            return Err(PortError::BranchMissing {
                port: "git",
                message: format!("the branch `{branch}` is not on the remote"),
            });
        }
        if self.fail_push.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "git push failed: network error".to_string(),
            });
        }
        let made = self.empties.borrow().get(on).cloned();
        let remote = self.remote_head.borrow().clone();
        match (made, remote) {
            (made, Some(remote)) if remote != *on && made.as_ref() != Some(&remote) => {
                return Ok(EmptyPush::Other(remote));
            }
            (Some(made), _) => return Ok(EmptyPush::Pushed(made)),
            _ => {}
        }
        let commit = self.new_commit();
        let tree = self.trees.borrow().get(on).cloned();
        let tree = tree.unwrap_or_else(|| format!("tree-{}", on.0));
        self.trees.borrow_mut().insert(commit.clone(), tree);
        self.parents.borrow_mut().insert(commit.clone(), on.clone());
        self.empties.borrow_mut().insert(on.clone(), commit.clone());
        self.pushed.borrow_mut().push(commit.clone());
        if self.remote_head.borrow().is_some() {
            *self.remote_head.borrow_mut() = Some(commit.clone());
        }
        Ok(EmptyPush::Pushed(commit))
    }

    fn conflicts_with_main(
        &self,
        _worktree: &Worktree,
        _commit: &CommitSha,
    ) -> Result<bool, PortError> {
        if let Some(error) = self.conflict_probe_error.borrow_mut().take() {
            return Err(error);
        }
        let result = self.merge_main.borrow();
        Ok(self.merge_main_after.get() == 0
            && !self.holds_main(&result)
            && matches!(*result, MergeMain::Conflict { .. }))
    }

    /// A `Merged` commit already at the head is `UpToDate`: main is in it.
    fn merge_main(&self, _worktree: &Worktree) -> Result<MergeMain, PortError> {
        if self.fail_merge.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "merge_main failed".to_string(),
            });
        }
        if let Some((git, real)) = self.real_merge.borrow().as_ref() {
            git.merge_main(real)?;
        }
        if let Some((_, main, _)) = self.merging.borrow().as_ref() {
            return Ok(MergeMain::Conflict {
                main: main.clone(),
                paths: Vec::new(),
            });
        }
        if self.merge_main_after.get() > 0 {
            self.merge_main_after.set(self.merge_main_after.get() - 1);
            return Ok(MergeMain::UpToDate);
        }
        let result = self.merge_main.borrow().clone();
        // A branch that holds main already, as a merge of it or a repaired
        // merge of it, is up to date, as git finds.
        if self.holds_main(&result) {
            return Ok(MergeMain::UpToDate);
        }
        match &result {
            MergeMain::Merged(commit) => {
                let onto = self.branch_head();
                self.main_merges.borrow_mut().insert(commit.clone(), onto);
                *self.head.borrow_mut() = Some(commit.clone());
                // The merge brought main's workflow files.
                self.workflow_behind.borrow_mut().clear();
            }
            MergeMain::Conflict { main, paths } => {
                let head = self.branch_head();
                *self.merging.borrow_mut() = Some((head, main.clone(), paths.clone()));
            }
            MergeMain::UpToDate => {}
        }
        Ok(result)
    }

    /// The head amended as a new commit with the same parents, when it is
    /// a merge and [`FakeGit::set_renumber`] gave renumbers.
    fn renumber_migrations(
        &self,
        _worktree: &Worktree,
        _migrations: &Migrations,
        merge: &CommitSha,
    ) -> Result<Option<Renumbered>, PortError> {
        self.renumber_calls.set(self.renumber_calls.get() + 1);
        let head = self.branch_head();
        let onto = self.main_merges.borrow().get(merge).cloned();
        let parents = self.merges.borrow().get(merge).cloned();
        if (onto.is_none() && parents.is_none()) || self.renumber.borrow().is_empty() {
            return Ok(None);
        }
        let renumbers = self.renumber.take();
        let commit = self.new_commit();
        self.parents
            .borrow_mut()
            .insert(commit.clone(), head.clone());
        if &head != merge {
            // A commit on top of the job's commits: a plain one.
            *self.head.borrow_mut() = Some(commit.clone());
            self.renumber_commits.borrow_mut().push(commit.clone());
            return Ok(Some(Renumbered { commit, renumbers }));
        }
        self.amend_merge(&head, &commit);
        Ok(Some(Renumbered { commit, renumbers }))
    }

    fn undo_renumber(
        &self,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError> {
        if !self.renumber_commits.borrow().contains(head) {
            return Ok(None);
        }
        let Some(parent) = self.parents.borrow().get(head).cloned() else {
            return Ok(None);
        };
        self.reset(worktree, &parent)?;
        Ok(Some(parent))
    }

    fn abort_merge(&self, _worktree: &Worktree) -> Result<(), PortError> {
        *self.merging.borrow_mut() = None;
        Ok(())
    }

    fn take_main(&self, _worktree: &Worktree, paths: &[String]) -> Result<(), PortError> {
        if self.fail_take_main.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "stopped taking main's copy".to_string(),
            });
        }
        let mut taken = self.taken.borrow_mut();
        for path in paths {
            if !taken.contains(path) {
                taken.push(path.clone());
            }
        }
        Ok(())
    }

    fn reset(&self, _worktree: &Worktree, to: &CommitSha) -> Result<(), PortError> {
        *self.merging.borrow_mut() = None;
        let mut commit = Some(to.clone());
        let saved = self.marker_commits.borrow();
        let parents = self.parents.borrow();
        let merges = self.merges.borrow();
        let mut markers = Vec::new();
        while let Some(sha) = commit {
            if let Some(paths) = saved.get(&sha) {
                markers = paths.clone();
                break;
            }
            commit = parents.get(&sha).cloned().or_else(|| {
                merges
                    .get(&sha)
                    .and_then(|parents| parents.first().cloned())
            });
        }
        *self.markers.borrow_mut() = markers;
        self.uncommitted.borrow_mut().clear();
        *self.head.borrow_mut() = Some(to.clone());
        Ok(())
    }

    fn reset_keep(&self, worktree: &Worktree, to: &CommitSha) -> Result<(), PortError> {
        if self.edit_at_reset_keep.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "local changes would be overwritten".to_string(),
            });
        }
        self.reset(worktree, to)?;
        if self.head_fails_after_reset_keep.get() == 1 {
            self.head_fails_after_reset_keep.set(2);
        }
        if let Some(head) = self.head_moves_after_reset_keep.borrow_mut().take() {
            *self.head.borrow_mut() = Some(head);
        }
        Ok(())
    }

    fn stray_paths(&self, _worktree: &Worktree) -> Result<Vec<String>, PortError> {
        match self.real.borrow().as_ref() {
            Some((git, real)) => git.stray_paths(real),
            None => Ok(self.strays.borrow().clone()),
        }
    }

    /// With a real worktree, the real one's strays, reset to its own head:
    /// the fake's commits are not in it.
    fn discard_strays(
        &self,
        _worktree: &Worktree,
        to: &CommitSha,
    ) -> Result<Vec<String>, PortError> {
        if self.fail_discard.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "discard cut off".to_string(),
            });
        }
        let found = match self.real.borrow().as_ref() {
            Some((git, real)) => git.discard_strays(real, &git.current_head(real)?)?,
            None => std::mem::take(&mut *self.strays.borrow_mut()),
        };
        if !found.is_empty() {
            self.discards.borrow_mut().push((to.clone(), found.clone()));
        }
        Ok(found)
    }

    fn tree(&self, worktree: &Worktree, commit: &CommitSha) -> Result<String, PortError> {
        if let Some((git, real)) = self.real.borrow().as_ref() {
            return git.tree(real, commit);
        }
        if self.unread_trees.borrow().contains(commit) {
            return Err(PortError::Failed {
                port: "git",
                message: "tree read failed".into(),
            });
        }
        self.read_on(worktree)?;
        let trees = self.trees.borrow();
        Ok(trees
            .get(commit)
            .cloned()
            .unwrap_or_else(|| format!("tree-{}", commit.0)))
    }

    /// The last commit `save_wip` pushed.
    fn saved_head(&self, _worktree: &Worktree) -> Result<Option<CommitSha>, PortError> {
        Ok(self.saved.borrow().last().cloned())
    }

    fn main_head(&self, worktree: &Worktree) -> Result<Option<CommitSha>, PortError> {
        self.read_on(worktree)?;
        Ok(Some(self.main_head.borrow().clone()))
    }

    fn merge_base(
        &self,
        worktree: &Worktree,
        _commit: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError> {
        self.read_on(worktree)?;
        Ok(self.merge_base.borrow().clone())
    }

    fn parents(
        &self,
        _worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Vec<CommitSha>, PortError> {
        if let Some(parents) = self.merges.borrow().get(commit) {
            return Ok(parents.clone());
        }
        Ok(self
            .parents
            .borrow()
            .get(commit)
            .cloned()
            .into_iter()
            .collect())
    }

    fn conflict_markers(
        &self,
        _worktree: &Worktree,
        paths: &[String],
    ) -> Result<Vec<String>, PortError> {
        let markers = self.markers.borrow();
        Ok(paths
            .iter()
            .filter(|p| markers.contains(p))
            .cloned()
            .collect())
    }

    fn is_main_merge(
        &self,
        _worktree: &Worktree,
        commit: &CommitSha,
        onto: &CommitSha,
    ) -> Result<bool, PortError> {
        Ok(self.main_merges.borrow().get(commit) == Some(onto))
    }

    /// A merge of main git reproduces: any not resolved by hand.
    fn reproduces_merge(
        &self,
        _worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<bool, PortError> {
        Ok(self.main_merges.borrow().contains_key(commit)
            && !self.by_hand.borrow().contains(commit))
    }

    /// The base is main; any commit made on the branch is not.
    fn ahead_of_main(&self, _worktree: &Worktree) -> Result<bool, PortError> {
        Ok(self.branch_head().0 != BASE)
    }

    /// Main holds the base and any commit the fake did not make on a branch.
    fn commit_on_base(&self, _repo: &str, commit: &str) -> Result<bool, PortError> {
        Ok(self.on_base(commit))
    }

    fn is_ancestor(
        &self,
        _worktree: &Worktree,
        ancestor: &CommitSha,
        descendant: &CommitSha,
    ) -> Result<bool, PortError> {
        if let Some(error) = self.ancestry_error.borrow().as_ref() {
            return Err(error.clone());
        }
        if self.fail_ancestry.get() > 0 {
            self.fail_ancestry.set(self.fail_ancestry.get() - 1);
            return Err(PortError::Failed {
                port: "git",
                message: "ancestry read failed".into(),
            });
        }
        // A `locate_next` that is not `Here` says the recorded worktree is
        // not on this host: git cannot run in it.
        if matches!(
            *self.locate.borrow(),
            Some(Located::Rerooted { .. } | Located::Missing)
        ) {
            return Err(PortError::Failed {
                port: "git",
                message: "is_ancestor: the recorded worktree is not on this host".to_string(),
            });
        }
        let mut moves = self.moves_on_ancestor.borrow_mut();
        if let Some((call, head)) = moves.take() {
            match call {
                1 => self.set_head(head),
                _ => *moves = Some((call - 1, head)),
            }
        }
        drop(moves);
        let parents = self.parents.borrow();
        let mut at = Some(descendant);
        while let Some(commit) = at {
            if commit == ancestor {
                return Ok(true);
            }
            at = parents.get(commit);
        }
        Ok(false)
    }

    fn remove_worktree(&self, _repo: &str, ticket: TicketId) -> Result<Worktree, PortError> {
        if self.fail_remove.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "remove_worktree failed".to_string(),
            });
        }
        let worktree = located(ticket);
        self.existing.borrow_mut().retain(|t| *t != ticket);
        self.scratch_standing.borrow_mut().retain(|t| *t != ticket);
        self.removed.borrow_mut().push(worktree.clone());
        Ok(worktree)
    }

    fn remove_scratch_checkout(&self, _repo: &str, ticket: TicketId) -> Result<(), PortError> {
        self.scratch_standing.borrow_mut().retain(|t| *t != ticket);
        self.scratch_removed.borrow_mut().push(ticket);
        Ok(())
    }

    fn clear_build(
        &self,
        _repo: &str,
        _ticket: TicketId,
        _paths: Option<&[String]>,
    ) -> Result<Vec<super::ClearedPath>, PortError> {
        Ok(Vec::new())
    }

    fn delete_branch(
        &self,
        _repo: &str,
        ticket: TicketId,
        imported: Option<&str>,
    ) -> Result<String, PortError> {
        let branch = imported.map_or_else(|| located(ticket).branch, str::to_string);
        // The wip ref goes with the branch, and the save in it.
        self.unused_save.borrow_mut().take();
        let mut deleted = self.deleted.borrow_mut();
        // Deleting a branch already gone adds nothing.
        if !deleted.contains(&branch) {
            deleted.push(branch.clone());
        }
        if self.fail_after_delete.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "stopped after the delete".to_string(),
            });
        }
        Ok(branch)
    }

    fn state(&self, repo: &str, ticket: TicketId) -> Result<Option<WorktreeState>, PortError> {
        if let Some((git, _)) = self.real.borrow().as_ref() {
            return git.state(repo, ticket);
        }
        if self.fail_state.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "git status: not a git repository".to_string(),
            });
        }
        if !self.has_worktree(ticket) {
            return Ok(None);
        }
        Ok(Some(WorktreeState {
            head: self.branch_head(),
            uncommitted: self.uncommitted.borrow().clone(),
        }))
    }

    /// The saved commit is `saved-<ticket>`; the head does not move.
    fn save_closed(&self, _repo: &str, ticket: TicketId) -> Result<Option<CommitSha>, PortError> {
        if !self.has_worktree(ticket) {
            return Ok(None);
        }
        self.saves.set(self.saves.get() + 1);
        if self.fail_save.replace(false) {
            return Err(PortError::Failed {
                port: "git",
                message: "push refs/yard/closed: refused by the fake remote".to_string(),
            });
        }
        // As GitHub: a workflow change the ref does not hold yet is refused
        // to a token without `workflows`; one it holds is accepted.
        let held = self.closed_held.borrow();
        let anyway = self
            .refuse_save_workflows
            .replace(false)
            .then(|| ".github/workflows/ci.yml".to_string());
        let unheld = self
            .closed_workflows
            .borrow()
            .iter()
            .find(|path| !held.contains(path))
            .cloned();
        if let Some(path) = anyway.or(unheld) {
            return Err(PortError::Failed {
                port: "git",
                message: format!(
                    "git push failed: remote: refusing to allow a GitHub App to create or \
                     update workflow `{path}` without `workflows` permission"
                ),
            });
        }
        drop(held);
        let commit = CommitSha(format!("saved-{ticket}"));
        self.saved_paths
            .borrow_mut()
            .insert(ticket, self.uncommitted.borrow().clone());
        let parent = self.branch_head();
        self.parents.borrow_mut().insert(commit.clone(), parent);
        self.closed.borrow_mut().insert(ticket, commit.clone());
        Ok(Some(commit))
    }

    fn delete_closed(&self, _repo: &str, ticket: TicketId) -> Result<(), PortError> {
        self.closed.borrow_mut().remove(&ticket);
        Ok(())
    }

    /// The commit is `saved-<ticket>`, as `save_closed` names it; each path
    /// of [`FakeGit::set_closed_workflows`] differs from the remote branch
    /// and the base.
    fn closed_workflows(
        &self,
        _repo: &str,
        ticket: TicketId,
    ) -> Result<Option<ClosedWorkflows>, PortError> {
        if !self.has_worktree(ticket) {
            return Ok(None);
        }
        let files = self
            .closed_workflows
            .borrow()
            .iter()
            .map(|path| WorkflowFile {
                path: path.clone(),
                head: Some("on: push\njobs: {changed: {runs-on: x}}\n".to_string()),
                remote: None,
                base: Some("on: push\njobs: {base: {runs-on: x}}\n".to_string()),
            })
            .collect();
        Ok(Some(ClosedWorkflows {
            commit: CommitSha(format!("saved-{ticket}")),
            files,
        }))
    }

    /// The bundle's bytes are `bundle <ticket> <commit>`.
    fn bundle_commit(
        &self,
        _repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<Vec<u8>, PortError> {
        if !self.has_worktree(ticket) {
            return Err(PortError::Failed {
                port: "git",
                message: format!("{ticket} has no worktree on this host"),
            });
        }
        Ok(format!("bundle {ticket} {}", commit.0).into_bytes())
    }

    /// yardd's clone is `clones/<repo>`.
    fn save_parked(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
        branch: &str,
    ) -> Result<PathBuf, PortError> {
        if self.fail_save_parked.replace(false) {
            let message = format!("the bundle of {ticket}'s head never arrived");
            return Err(PortError::Failed {
                port: "git",
                message,
            });
        }
        let mut parked = self.parked.borrow_mut();
        parked.retain(|(kept, _)| kept != branch);
        parked.push((branch.to_string(), commit.clone()));
        Ok(PathBuf::from(format!("clones/{repo}")))
    }

    fn delete_parked(
        &self,
        _repo: &str,
        branch: &str,
        commit: Option<&CommitSha>,
    ) -> Result<(), PortError> {
        let mut parked = self.parked.borrow_mut();
        parked.retain(|(kept, head)| kept != branch || commit.is_some_and(|c| c != head));
        // As `LiveGit`: a close (no `commit`) removes the kept save too.
        if commit.is_none() {
            self.kept.borrow_mut().retain(|(kept, _)| kept != branch);
        }
        Ok(())
    }
}

/// The worktree `worktree` gives `ticket`, made or found.
/// Directory entries from name and text pairs.
fn dir_files(files: &[(&str, &str)]) -> Vec<DirFile> {
    files
        .iter()
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
}

pub fn located(ticket: TicketId) -> Worktree {
    Worktree {
        path: PathBuf::from(format!("worktrees/{ticket}")),
        branch: format!("yard/{ticket}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_with_nothing_changed_fails_without_a_changed_call_first() {
        let git = FakeGit::new();
        let worktree = git.worktree("repo", TicketId(1)).unwrap();
        git.leave_unchanged();

        assert!(git.commit(&worktree, "nothing").is_err());
        assert!(git.pushed().is_empty());
        // The failed commit did not use up the setting: `changed` still
        // says nothing changed, once.
        assert!(!git.changed(&worktree).unwrap());
        assert!(git.changed(&worktree).unwrap());
        assert_eq!(
            git.commit(&worktree, "work").unwrap(),
            CommitSha("c1".into())
        );
    }
}
