//! Git in a ticket's worktree.

pub mod fake;
pub mod live;
pub(crate) mod migrations;
pub(crate) mod remote;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::PortError;
use crate::types::{CommitSha, TicketId};

/// What [`Git::push_job`] pushed for an edit job (harness.md, Edit mode).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobPush {
    /// The remote branch, `job/<id>`; `None` when the job changed nothing,
    /// so nothing was pushed.
    pub(crate) branch: Option<String>,
    /// The commit pushed.
    pub(crate) head: Option<CommitSha>,
    /// `git diff --shortstat` of the branch against its base, or `no change`.
    pub(crate) diff_stat: String,
}

/// The branch edit job `job` pushes to: never main, never a lane's.
pub(crate) fn job_branch(job: i64) -> String {
    format!("job/{job}")
}

fn no_edit_jobs(repo: &str, job: i64, base: &str) -> PortError {
    PortError::Failed {
        port: "git",
        message: format!("{repo}: edit job {job} (base `{base}`) runs only in yardd's own clone"),
    }
}

/// A file of a directory read from git: its name and its text.
pub(crate) type DirFile = (String, String);

/// A ticket's checkout and the branch it is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
}

/// What [`Git::commit_patch`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchCommit {
    Committed(CommitSha),
    /// The branch already holds the patch: nothing was committed.
    AlreadyIn,
    /// Git's reason; nothing was changed.
    DoesNotApply(String),
}

/// What [`Git::push_empty`] found or left at the remote branch's head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmptyPush {
    /// The empty commit on top of the head named, pushed now or by an
    /// earlier call.
    Pushed(CommitSha),
    /// The remote branch is at another commit: nothing was pushed.
    Other(CommitSha),
}

/// What merging main into the branch did. Branches are never rebased.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMain {
    UpToDate,
    Merged(CommitSha),
    /// The merge conflicts and is left in progress in the worktree, with
    /// the conflicted `paths` holding markers. `main` is the main commit
    /// being merged. [`Git::abort_merge`] drops it.
    Conflict {
        main: CommitSha,
        paths: Vec<String>,
    },
}

/// A repo's migrations, as yard renumbers them (`[repos."<owner>/<name>"]
/// migrations`): each entry of `dir` is one migration, named
/// `<version>_<rest>`, applied in name order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Migrations {
    /// The directory, relative to the repo's root.
    pub dir: String,
    /// How a version is written.
    pub version: VersionFormat,
}

/// How a migration's version is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VersionFormat {
    /// A UTC date and minute, `YYYYMMDDHHMM`.
    #[serde(rename = "YYYYMMDDHHMM")]
    Minute,
    /// A UTC date and second, `YYYYMMDDHHMMSS`.
    #[serde(rename = "YYYYMMDDHHMMSS")]
    Second,
    /// A decimal number, zero-padded to one width.
    #[serde(rename = "number")]
    Number,
}

/// One migration of the branch renamed to sort after main's newest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renumber {
    /// The entry's name before, in the migrations directory.
    pub from: String,
    /// Its name after.
    pub to: String,
    /// The files, by path from the repo's root, whose references to it were
    /// updated.
    pub files: Vec<String>,
}

/// The branch's migrations renumbered: `commit` is the new head, the merge
/// commit amended with the same parents, or, when the job committed after
/// the merge, a commit of yard's on top of the head (t-802).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renumbered {
    pub(crate) commit: CommitSha,
    pub(crate) renumbers: Vec<Renumber>,
}

/// Two commits merged in memory (`git merge-tree --write-tree`): the tree
/// git's own merge gives, and the files that conflicted. Where a file
/// conflicted, the tree holds it with conflict markers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeTree {
    pub(crate) tree: String,
    pub(crate) conflicted: Vec<String>,
}

/// How a merge of main differs from the merge git makes of its two parents:
/// what a review of the resolution reads (conductor-holes.md section 1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    /// The files git's own merge of the parents conflicted in.
    pub(crate) conflicted: Vec<String>,
    /// The files whose content in the merge commit is not git's own merge,
    /// conflicted or not.
    pub(crate) differs: Vec<String>,
    /// Per file of `conflicted` and `differs`: the merge commit against git's
    /// own merge, and, where the file conflicted, against each parent.
    pub(crate) diff: String,
    /// Per file named, the subject lines of the base branch's commits since
    /// the merge base that touched it, newest first.
    pub(crate) subjects: Vec<(String, Vec<String>)>,
    /// Each file `git show --remerge-diff` shows for the merge commit: the
    /// commit against git's own merge, conflict markers and all.
    #[serde(default)]
    pub(crate) remerged: Vec<Remerged>,
    /// The conflicted files that are binary, whose lines no count sees.
    #[serde(default)]
    pub(crate) binary: Vec<String>,
    /// Per conflicted file, each change of either side the merge commit
    /// undid, in file order.
    #[serde(default)]
    pub(crate) undone: Vec<Undone>,
}

/// The commits a repair job made after its merge commit, as one diff: what
/// the merge's measures add and the `merge` review reads after the
/// resolution (t-802, D-802-1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUp {
    /// Per file the diff touches, the lines it adds and removes; a binary
    /// file counts none.
    pub(crate) files: Vec<Remerged>,
    /// `git diff <merge> <head>`.
    pub(crate) diff: String,
    /// The commits after the merge up to the head, first-parent, oldest
    /// first.
    #[serde(default)]
    pub(crate) commits: Vec<CommitSha>,
}

/// One file of a merge commit's remerge diff.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remerged {
    pub path: String,
    /// Shown under a `remerge CONFLICT` header: the file conflicted.
    pub conflicted: bool,
    /// Lines the merge commit adds against git's own merge, conflict-marker
    /// lines left out.
    pub added: u32,
    /// Lines it removes, conflict-marker lines left out.
    pub removed: u32,
}

/// A branch whose diff against main is empty though it has commits of its
/// own: main carries its change already (pipeline.md, "Already on main").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnMain {
    /// The newest main commit that changed a path the branch's own commits
    /// change: the one that most likely carries the change. `None` when no
    /// main commit touched any of them.
    pub commit: Option<CommitSha>,
}

/// One file the ticket's branch changes against main, with its line counts
/// (pipeline.md, "Splitting a big ticket"): a renamed file under its new
/// path, counting only the lines it changed; a binary file counts none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileLines {
    pub(crate) path: String,
    pub(crate) added: u32,
    pub(crate) deleted: u32,
}

/// One file's lines that git's move detection (`--color-moved=zebra`) marks
/// as moved in the ticket's branch against main: lines removed here that are
/// added unchanged elsewhere in the diff, and lines added here that were
/// removed elsewhere. Under the path [`FileLines`] gives the file
/// (pipeline.md, "Splitting a big ticket"; t-1151). The lines' text is kept
/// so a removal pairs only with an addition of the same text, whatever
/// paths are left out of the count.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedLines {
    pub(crate) path: String,
    pub(crate) removed: Vec<String>,
    pub(crate) added: Vec<String>,
}

/// A change one side of a merge made that the merge commit undid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Undone {
    pub file: String,
    /// The side deleted the line and the merge holds it; otherwise the side
    /// added the line and the merge lacks it.
    pub restored: bool,
    /// The subject of the main commit that made the change; `None` for a
    /// change the branch made.
    pub main: Option<String>,
    pub line: String,
}

/// One file under `.github/workflows/` as three commits hold it: the head
/// to be pushed, the head of the remote branch the push goes to, and the
/// newest commit of the base branch that the head descends from. `None`
/// where that commit has no such file, or there is no remote branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowFile {
    pub path: String,
    pub head: Option<String>,
    pub remote: Option<String>,
    pub base: Option<String>,
}

/// What [`Git::workflow_files`] read: the remote branch's head it compared
/// against (`None` when the branch is not on the remote), every workflow
/// file on the three sides, and `behind`: each workflow path whose file at
/// the head is the merge-base's and not main's tip's, a change main made
/// after the branch forked (t-1170). Empty when the head shares no history
/// with main.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowFiles {
    pub(crate) remote: Option<CommitSha>,
    pub(crate) files: Vec<WorkflowFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) behind: Vec<String>,
}

/// What a close would save, read before it is pushed: the commit
/// [`Git::save_closed`] would push and the workflow files at it, against
/// the remote branch's head and the base branch (parks.md section 3b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedWorkflows {
    pub(crate) commit: CommitSha,
    pub(crate) files: Vec<WorkflowFile>,
}

/// One `park_clean` path a [`Git::clear_build`] looked at, present in the
/// worktree: deleted, with the bytes freed, or left whole, saying why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearedPath {
    /// As listed, relative to the worktree.
    pub(crate) path: String,
    /// The bytes the worktree's disk gained; 0 when skipped.
    pub(crate) bytes: u64,
    /// Why it was left whole, when it was.
    #[serde(default)]
    pub(crate) skipped: Option<String>,
}

/// What a ticket's worktree holds now, read before a job is stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeState {
    pub head: CommitSha,
    /// The paths of its changed, new and deleted files, untracked ones
    /// included and ignored ones left out.
    pub uncommitted: Vec<String>,
}

/// Where [`Git::locate`] starts a worktree from (parks.md section 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "from", content = "commit")]
pub enum Start {
    /// The newer of the branch's head and the ticket's [`wip_ref`]; a local
    /// ticket branch that already holds it is kept.
    Wip,
    /// As [`Start::Wip`], but the newest save is this commit, which the
    /// remote refused for a workflow edit: it is kept under [`kept_ref`]
    /// ([`Git::keep_refused_save`]) and stands in for the wip ref.
    Kept(CommitSha),
    /// The branch's head: a move gave the saved work up (`--from-branch`).
    Branch,
    /// This commit, which a move recorded as the newest save while giving the
    /// later jobs' work up. The wip ref may have moved past it, so it is read
    /// by name; the local ticket branch is reset to it.
    Commit(CommitSha),
    /// The branch's head, else nothing: a move gave up everything and found
    /// no save. A local ticket branch is reset to the head, or dropped when
    /// nothing is pushed, so the caller starts fresh from the base.
    Base,
}

/// Where a ticket's work is on this host, against the worktree its record
/// names (worker.md section 7: a runner uses no path outside its roots).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "located")]
pub enum Located {
    /// The recorded path is a worktree of the repo's clone under this host's
    /// worktree root: use it.
    Here,
    /// It is not, so a worktree for the ticket's branch was made under the
    /// root, from the newer of the branch's head on the remote and the head
    /// saved under [`wip_ref`]. `commit` is its head.
    Rerooted {
        worktree: Worktree,
        commit: CommitSha,
    },
    /// It is not, and the remote has neither to start from.
    Missing,
}

/// The ref a branch's unpushed head is saved under on the remote (parks.md
/// section 3).
pub(crate) fn wip_ref(branch: &str) -> String {
    format!("refs/yard/wip/{branch}")
}

/// The ref a `workflow_edit` park's head is kept under in yardd's own clone
/// of the repo, never on the remote (parks.md section 3b, D-816-1).
pub(crate) fn parked_ref(branch: &str) -> String {
    format!("refs/yard/parked/{branch}")
}

/// The ref a save the remote refused for a workflow edit is kept under in
/// yardd's own clone of the repo, never on the remote (parks.md section 3);
/// a lane host that starts from it is sent the commit under the same name.
pub fn kept_ref(branch: &str) -> String {
    format!("refs/yard/kept/{branch}")
}

/// The ref a closed ticket's work is kept under on the remote.
pub(crate) fn closed_ref(ticket: TicketId) -> String {
    format!("refs/yard/closed/{ticket}")
}

impl Resolution {
    /// The files the resolution names: conflicted, then differing, each once.
    pub(crate) fn files(&self) -> Vec<String> {
        let mut files = self.conflicted.clone();
        for file in &self.differs {
            if !files.contains(file) {
                files.push(file.clone());
            }
        }
        files
    }
}

/// The subject of a commit that saves uncommitted work over the head. A
/// worktree made from it checks out its parent and lays its files over that
/// as uncommitted changes.
pub(crate) const WIP_SUBJECT: &str = "yard: uncommitted work at the end of a job";

/// A trailer line of that commit's message. The subject alone does not tell
/// a saved commit from an ordinary one that happens to carry it: a commit is
/// a save only with this line too, and exactly one parent.
pub(crate) const WIP_TRAILER: &str = "Yard-Wip: saved";

/// The message of the commit yard adds on top of a repair job's commits
/// when it renumbers the branch's migrations over them (t-802): a subject,
/// then a trailer as the save commits carry.
pub(crate) const RENUMBER_MESSAGE: &str =
    "yard: renumber the branch's migrations after main's\n\nYard-Renumber: migrations";

pub trait Git {
    /// Create the ticket's worktree and branch, or return the ones that exist.
    fn worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError>;

    /// As [`Git::worktree`], but never reading the ticket's [`wip_ref`]: a
    /// worktree it makes starts from the branch's local or pushed head, else
    /// the base. For a ticket whose move gave all its work up (`saved:
    /// "none"`): a save that failed or went unrecorded may still have moved
    /// the wip ref, and that work stays given up.
    fn fresh_worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError>;

    /// As [`Git::worktree`], for a ticket whose work is on the remote branch
    /// `branch`: the ticket's branch starts from it and tracks it, and a push
    /// or fetch of the worktree goes to it. `None` when neither the ticket's
    /// branch nor `branch` on the remote exists; it never starts from main.
    fn worktree_on(
        &self,
        repo: &str,
        ticket: TicketId,
        branch: &str,
    ) -> Result<Option<Worktree>, PortError>;

    /// A scratch checkout of `commit`, detached, apart from the ticket's own
    /// worktree and branch: the commit is fetched from the remote and checked
    /// out under a path of its own, made clean when it exists. Nothing of the
    /// ticket's worktree, branch or wip ref is read or changed, so work an
    /// earlier job left on this host stays as it was. `None` when the
    /// remote does not hold `commit`. [`Git::remove_worktree`] removes it
    /// with the ticket's worktree.
    fn scratch_checkout(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<Option<Worktree>, PortError>;

    /// Whether `recorded`, the worktree the ticket's record names, can be
    /// used here, and if not, a worktree made for it under this host's root
    /// from what the remote holds: the ticket's remote branch (`branch`, the
    /// one a moved ticket's work is on, else its own) or its [`wip_ref`], as
    /// `start` says ([`Start::Kept`] takes the kept save for the wip ref).
    /// After a move that gave work up (`--from-branch`,
    /// parks.md section 3) `start` is not [`Start::Wip`], and a local ticket
    /// branch this host kept from an earlier stay is reset to it, so the
    /// work given up does not come back. Never starts from main. A worktree
    /// a call before made is found again.
    ///
    /// A worktree it makes is clean: when the start is saved uncommitted
    /// work, it checks out the save's parent and keeps the save aside for
    /// [`Git::restore_saved`], so a step of yardd's (a merge of main at
    /// `wait_ci`) never runs git over it (parks.md section 3, t-747).
    fn locate(
        &self,
        repo: &str,
        ticket: TicketId,
        recorded: &Worktree,
        branch: Option<&str>,
        start: &Start,
    ) -> Result<Located, PortError>;

    /// Lay the saved uncommitted work a [`Git::locate`] kept aside over the
    /// worktree as uncommitted changes, at the start of a job. Its change
    /// against its parent is merged onto the head as it is now, which a
    /// merge of main may have moved; a file both changed keeps git's
    /// conflict markers. Returns the save laid, `None` when none was kept.
    fn restore_saved(&self, worktree: &Worktree) -> Result<Option<CommitSha>, PortError>;

    /// The save of uncommitted work the ticket's [`wip_ref`] holds when it
    /// is not in the history of `head`, the head being merged or closed:
    /// work no later step used. `None` when the ref is gone, holds an
    /// ordinary commit, or `head` holds it. Found by repo and ticket.
    fn unused_save(
        &self,
        repo: &str,
        ticket: TicketId,
        head: Option<&CommitSha>,
    ) -> Result<Option<CommitSha>, PortError>;

    /// Whether the worktree has any change to commit: a changed, new or
    /// deleted file.
    fn changed(&self, worktree: &Worktree) -> Result<bool, PortError>;

    /// After a successful repair's lineage and marker checks, move only
    /// recorded, unchanged, untracked yard copies into its git directory.
    /// Edited copies and user files remain changes and still park the lane.
    fn set_aside_saved_copies(&self, _worktree: &Worktree) -> Result<(), PortError> {
        Ok(())
    }

    /// Commit every change in the worktree and return the branch head. Fails
    /// when nothing changed; ask [`Git::changed`] first.
    fn commit(&self, worktree: &Worktree, message: &str) -> Result<CommitSha, PortError>;

    /// Commit `patch`, a `git diff` against a head of this branch, by
    /// itself on the branch head, and leave the worktree and index holding
    /// it. Other uncommitted changes stay uncommitted. Nothing is committed
    /// when the head already holds the patch, or a commit with `message`
    /// past main made exactly it, so the change may be edited since. No
    /// hook runs.
    fn commit_patch(
        &self,
        worktree: &Worktree,
        patch: &str,
        message: &str,
    ) -> Result<PatchCommit, PortError>;

    /// The commit the worktree's branch is on now, whether or not this
    /// session made it. A step that must know where a job left the branch
    /// reads it here, never from the record.
    fn current_head(&self, worktree: &Worktree) -> Result<CommitSha, PortError>;

    /// Push the branch and return the commit that was pushed. Never forces.
    /// A branch made by [`Git::worktree_on`] is pushed only while its remote
    /// branch is there: one deleted since fails with
    /// [`PortError::BranchMissing`], and is not made again.
    ///
    /// A head that rewrote a pushed commit is rebuilt on the remote head,
    /// with its tree, only when the remote head is `own_last_push`: the
    /// commit the conductor has recorded as this ticket's last push. Any other
    /// remote head is rejected, whatever this clone has fetched since.
    fn push(
        &self,
        worktree: &Worktree,
        own_last_push: Option<&CommitSha>,
    ) -> Result<CommitSha, PortError>;

    /// Move the worktree's branch from `from` to `to`, a commit with the
    /// same tree (a rebuilt head the push returned), without touching the
    /// files or the index. Fails when the branch is not at `from`.
    fn move_branch(
        &self,
        worktree: &Worktree,
        from: &CommitSha,
        to: &CommitSha,
    ) -> Result<(), PortError>;

    /// Push one empty commit, with the tree of `on` and `on` as its only
    /// parent, over a remote branch that is at `on`, so a merge asked for at
    /// `on` can no longer land. A remote branch already at such a commit is
    /// left there and that commit returned, so a call whose answer was lost
    /// is made again safely. The worktree's own branch does not move:
    /// [`Git::move_branch`] does that. [`PortError::BranchMissing`] when the
    /// branch is not on the remote; it is never made again.
    fn push_empty(&self, worktree: &Worktree, on: &CommitSha) -> Result<EmptyPush, PortError>;

    /// Save the worktree's work to [`wip_ref`] of its branch on the remote,
    /// and return the commit pushed: the head when nothing is uncommitted,
    /// else one commit on top of the head holding the worktree's files,
    /// untracked ones included and ignored ones left out, written through a
    /// temporary index. The worktree, its index and the branch do not move,
    /// and the branch itself is not pushed (`docs/design/parks.md`, section
    /// 3). The ref is outside `refs/heads/`, so it moves no PR and starts
    /// no workflow.
    fn save_wip(&self, worktree: &Worktree) -> Result<CommitSha, PortError>;

    /// Fetch main and test the pushed commit against it without changing the
    /// worktree or branch. Failure to fetch or merge is an error, not clean.
    fn conflicts_with_main(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<bool, PortError>;

    /// Merge main into the branch.
    fn merge_main(&self, worktree: &Worktree) -> Result<MergeMain, PortError>;

    /// When the head is a merge of main and a migration the branch adds
    /// under `migrations` takes a version main's newest has or sorts after,
    /// rename every migration the branch adds, in order, to versions after
    /// the newest at the head, update each reference to their names (the
    /// name without its extension, not inside a longer name) in tracked
    /// files, and amend `merge`, the merge commit, with it when it is the
    /// head, or, when commits sit above it, commit it on top of the head
    /// with [`RENUMBER_MESSAGE`] (t-802). The branch's migrations are those
    /// at the head and not at the newest main merged on the first-parent
    /// path above `merge`, or `merge`'s second parent when there is none.
    /// Later merges on that path must already have been validated as main.
    /// A migration main has
    /// is never renamed. `None`, with nothing changed, when no renumber is
    /// needed or one cannot be done mechanically: the worktree has
    /// uncommitted changes, a version does not read as the format, or a
    /// reference is in a file that is not text.
    fn renumber_migrations(
        &self,
        worktree: &Worktree,
        migrations: &Migrations,
        merge: &CommitSha,
    ) -> Result<Option<Renumbered>, PortError>;

    /// When `head` is a renumber commit yard added on top of a job's commits
    /// ([`RENUMBER_MESSAGE`], one parent), put the branch and the worktree
    /// back on its parent and return it; `None`, with nothing changed,
    /// otherwise. A pass that stopped after the renumber commit and before
    /// the record of it left the commit as the head: the job's own head is
    /// judged and renumbered again (t-802).
    fn undo_renumber(
        &self,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError>;

    /// Drop a merge left in progress, if any: the worktree is back at its head.
    fn abort_merge(&self, worktree: &Worktree) -> Result<(), PortError>;

    /// In a merge of main left in progress ([`MergeMain::Conflict`]), resolve
    /// each of `paths` to main's copy, the one at `MERGE_HEAD`, and stage it:
    /// a path main does not have is removed. The merge stays in progress,
    /// with any other conflicted path as it was (repos.md section 2,
    /// `generated`).
    fn take_main(&self, worktree: &Worktree, paths: &[String]) -> Result<(), PortError>;

    /// Put the branch and the worktree's tracked files at `to`, dropping any
    /// merge in progress and any uncommitted change to a tracked file.
    fn reset(&self, worktree: &Worktree, to: &CommitSha) -> Result<(), PortError>;

    /// As [`Git::reset`] (`git reset --keep`), but fails, changing nothing,
    /// when a tracked file has an uncommitted change that moving to `to`
    /// would overwrite: git refuses in the same step that moves, so an edit
    /// made after a read of [`Git::changed`] is never lost.
    fn reset_keep(&self, worktree: &Worktree, to: &CommitSha) -> Result<(), PortError>;

    /// The paths [`Git::discard_strays`] would discard, and nothing else
    /// done: read first, so the record of them is written before they are
    /// destroyed.
    fn stray_paths(&self, worktree: &Worktree) -> Result<Vec<String>, PortError>;

    /// What a review or verify job left in the worktree, discarded: the
    /// paths `git status --porcelain` names (tracked files changed, and
    /// untracked files not ignored, each on its own) and, when there are
    /// any, the branch and tracked files put at `to` and those untracked
    /// files deleted. Ignored files (build output, caches) stay. Empty, with
    /// nothing done, when the worktree is clean.
    fn discard_strays(&self, worktree: &Worktree, to: &CommitSha)
    -> Result<Vec<String>, PortError>;

    /// The git tree `commit` points at: its files, whatever commit holds
    /// them.
    fn tree(&self, worktree: &Worktree, commit: &CommitSha) -> Result<String, PortError>;

    /// Where `commit` left main as the clone last fetched it
    /// (`origin/<main>`): `git merge-base`, the base a check's diff is taken
    /// against, which its receipt is keyed by (`docs/design/pipeline.md`,
    /// "Receipts"). `None` when they share no commit or main is not
    /// fetched. No fetch.
    fn merge_base(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Option<CommitSha>, PortError>;

    /// The parents of `commit`, first parent first.
    fn parents(&self, worktree: &Worktree, commit: &CommitSha)
    -> Result<Vec<CommitSha>, PortError>;

    /// Of `paths`, those whose content at the head holds a conflict marker
    /// line (`<<<<<<< ` or `>>>>>>> `).
    fn conflict_markers(
        &self,
        worktree: &Worktree,
        paths: &[String],
    ) -> Result<Vec<String>, PortError>;

    /// Whether `commit` is a merge of main onto `onto`: two parents, the
    /// first `onto` and the second in main's history, fetched first, and not
    /// in `onto`'s; or a fast-forward, a commit in main's history whose own
    /// history holds `onto`.
    fn is_main_merge(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        onto: &CommitSha,
    ) -> Result<bool, PortError>;

    /// Whether `commit` is a merge whose tree is the one `git merge-tree
    /// --write-tree` gives for its two parents: a merge git makes clean, with
    /// nothing changed by hand. A commit without exactly two parents, a
    /// merge-tree that conflicts, and one that fails to run are not.
    fn reproduces_merge(&self, worktree: &Worktree, commit: &CommitSha) -> Result<bool, PortError>;

    /// Merge `ours` and `theirs` in memory, with no strategy option and no
    /// change to the worktree: the tree git's merge gives and the files that
    /// conflicted. Needs git 2.40 or later.
    fn merge_tree(
        &self,
        worktree: &Worktree,
        ours: &CommitSha,
        theirs: &CommitSha,
    ) -> Result<MergeTree, PortError>;

    /// For a merge commit with two parents whose tree is not the one
    /// [`Git::merge_tree`] gives for them, or whose merge conflicts: what the
    /// merge resolved by other means. `None` for a merge git makes clean and
    /// for a commit without exactly two parents.
    fn resolution(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Option<Resolution>, PortError>;

    /// The diff from `merge`, a repair's merge commit, to `head`, the
    /// commits after it (`git diff <merge> <head>`), with each file's line
    /// counts (t-802).
    fn follow_up(
        &self,
        worktree: &Worktree,
        merge: &CommitSha,
        head: &CommitSha,
    ) -> Result<FollowUp, PortError>;

    /// The size of the ticket's branch against main, as `git diff
    /// --shortstat` gives it: files changed, lines added and removed.
    fn diff_stat(&self, worktree: &Worktree) -> Result<String, PortError>;

    /// Each file the ticket's branch changes against where it left main,
    /// with the lines added and deleted in it: `git diff --numstat` with
    /// git's rename detection at its default threshold, so a moved file
    /// counts only the lines the move changed.
    fn branch_lines(&self, worktree: &Worktree) -> Result<Vec<FileLines>, PortError>;

    /// Each file of the same diff as [`Git::branch_lines`] holding lines
    /// git's move detection marks as moved, with how many it removed and
    /// added so; a file with none is left out. A renamed file's own move
    /// is already left out of its counts, so it shows none here.
    fn moved_lines(&self, worktree: &Worktree) -> Result<Vec<MovedLines>, PortError>;

    /// Each file that differs between commits `from` and `to`, with the
    /// lines added and deleted in it, read as [`Git::branch_lines`] reads
    /// them: what a fix changed since the head its reviewer read, for
    /// whether the verify resumes that reviewer (`docs/design/pipeline.md`,
    /// section 4, "Reviewers").
    fn lines_between(
        &self,
        worktree: &Worktree,
        from: &CommitSha,
        to: &CommitSha,
    ) -> Result<Vec<FileLines>, PortError>;

    /// What the branch holds, committed or not, for a job sent to finish an
    /// earlier one's work: `git status --short`, then the diff from where
    /// the branch left main to the files as they stand, then the text of each
    /// untracked file. Cut at 60 KiB.
    fn uncommitted(&self, worktree: &Worktree) -> Result<String, PortError>;

    /// The worktree's files against its head, as a patch: `git diff HEAD`
    /// after marking each untracked file with `git add -N`, so a new file
    /// shows whole. Empty when nothing changed (review-rounds.md, 2e).
    fn worktree_diff(&self, worktree: &Worktree) -> Result<String, PortError>;

    /// The paths the ticket's branch changes against current main: the files
    /// its pull request's diff holds, whichever commits made them. Fetch main
    /// first; a failed fetch is an error, not a diff against a stale ref.
    fn changed_paths(&self, worktree: &Worktree) -> Result<Vec<String>, PortError>;

    /// Whether current main carries the branch's change already: after a
    /// fetch of main, a merge of main into the branch would change nothing
    /// (the branch's diff, the pull request's, is empty). `None` when it
    /// would, or conflicts. Commits of the branch's own are not required: a
    /// head main already reaches is on main. The caller calls it only with a
    /// head a build recorded.
    fn already_on_main(&self, worktree: &Worktree) -> Result<Option<OnMain>, PortError>;

    /// The paths the worktree changes against its head, as `git status`
    /// names them (untracked files too, ignored ones not), whose file differs
    /// from the one at `commit`: changed, or there on one side only. What a
    /// regenerate after a merge of main wrote that is not main's copy, a
    /// drawing the branch's code changed (repos.md section 2, `generated`).
    /// A commit the worktree cannot read is an error. No fetch.
    fn differ_from(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Vec<String>, PortError>;

    /// The paths each commit a push of `source` would send changes: those
    /// of `source` that `origin/<main>` (as last fetched) lacks, each on its
    /// own, so an edit a later commit reverts is seen. A merge counts only
    /// what it changed past git's own merge of its parents (an evil edit, a
    /// conflict's resolution), not what a merge of main brought in. A
    /// full sha the worktree lacks is fetched from origin first: it may be
    /// another ticket's push. An error when `source` is still not a commit
    /// the worktree can read.
    fn pushed_paths(&self, worktree: &Worktree, source: &str) -> Result<Vec<String>, PortError>;

    /// The text of each file under `.github/workflows/` at the worktree's
    /// head, in path order: what tells why GitHub started no check.
    fn workflows(&self, worktree: &Worktree) -> Result<Vec<String>, PortError>;

    /// Every path under `.github/workflows/` at the worktree's head, at the
    /// head of the remote branch it pushes to (fetched first) and at the
    /// newest commit of main (`origin/<main>`, fetched first) that the head
    /// descends from, with its text at each: what decides whether a push
    /// edits a workflow (`docs/design/identities.md`, section 5, D-161-1).
    /// In path order, with the remote branch's head as it was read.
    fn workflow_files(&self, worktree: &Worktree) -> Result<WorkflowFiles, PortError>;

    /// The paths of `paths` that exist at main as the clone last fetched it
    /// (`origin/<main>`), in their order. No fetch.
    fn on_main(&self, worktree: &Worktree, paths: &[String]) -> Result<Vec<String>, PortError>;

    /// Whether file `path` at `commit` holds a line equal to `line`, both
    /// trimmed of whitespace at both ends: a Verifier's quote of the line
    /// that still shows a finding (D-203-1). A path the commit lacks, or
    /// that names no file, holds none; a commit the worktree cannot read is
    /// an error. No fetch.
    fn has_line(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        path: &str,
        line: &str,
    ) -> Result<bool, PortError>;

    /// Whether file `path` is at main as it is now (`origin/<main>`, fetched
    /// first under the clone lock; nothing is merged) and holds every one of
    /// `quotes`, each trimmed and found anywhere in the file's text: what a
    /// finding filed as its own ticket cites must be on main as it describes
    /// (t-506). No quotes asks only that the file is there. An unreadable
    /// base is an error.
    fn main_holds(
        &self,
        worktree: &Worktree,
        path: &str,
        quotes: &[String],
    ) -> Result<bool, PortError>;

    /// Whether what a finding cites at `commit` predates the branch (t-1024):
    /// file `path` is at the merge-base of `commit` with main (as
    /// `merge_base` gives it) and holds every one of `quotes`, each trimmed
    /// and found anywhere in its text, and none of `lines` (numbered in the
    /// file at `commit`) is one the branch added or changed since that base.
    /// No merge-base holds nothing. An unreadable commit is an error. No
    /// fetch.
    fn base_holds(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        path: &str,
        lines: &[u32],
        quotes: &[String],
    ) -> Result<bool, PortError>;

    /// Each regular file directly in directory `dir` at main as it is now
    /// (`origin/<main>`, fetched first under the clone lock; nothing is
    /// merged), as its name and its text, in name order. A directory main
    /// lacks gives none. An unreadable base is an error. The conductor reads
    /// the quarantine directory here (t-978).
    fn main_dir(&self, worktree: &Worktree, dir: &str) -> Result<Vec<DirFile>, PortError>;

    /// Each regular file directly in directory `dir` at `commit`, as
    /// `main_dir` gives them; a directory the commit lacks gives none. A
    /// commit the worktree cannot read is an error. No fetch.
    fn dir_at(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        dir: &str,
    ) -> Result<Vec<DirFile>, PortError>;

    /// Whether `path` is a file on the repo's base branch: fetches the base
    /// into the repo's clone first, then reads `origin/<main>`. A file only
    /// on a lane's branch is not there. `yard unpark --not-a-gap` asks it,
    /// so the document a ruling points at settled the question before the
    /// ticket's change (review-rounds.md, section 1f).
    fn exists_on_base(&self, repo: &str, path: &str) -> Result<bool, PortError>;

    /// Each regular file directly in directory `dir` at the repo's base
    /// branch, read in yardd's own clone after a fetch, as `main_dir` gives
    /// them. The dispatcher reads the quarantine directory here, with no
    /// ticket's worktree (t-1228).
    fn base_dir(&self, repo: &str, dir: &str) -> Result<Vec<DirFile>, PortError> {
        let _ = dir;
        Err(PortError::Failed {
            port: "git",
            message: format!("{repo}: the base branch is read in yardd's own clone"),
        })
    }

    /// Whether `commit` is on the repo's base branch: fetches the base into
    /// the repo's clone first (`yard tools deploy`).
    fn commit_on_base(&self, repo: &str, commit: &str) -> Result<bool, PortError> {
        Err(PortError::Failed {
            port: "git",
            message: format!(
                "{repo}: whether {commit} is on the base branch is read in yardd's own clone"
            ),
        })
    }

    /// The files under `paths`, from the repo's root, that differ between
    /// the commits `from` and `to`: fetches into the repo's clone first
    /// (`yard deploy start`).
    fn paths_between(
        &self,
        repo: &str,
        from: &str,
        to: &str,
        paths: &[&str],
    ) -> Result<Vec<String>, PortError> {
        let _ = paths;
        Err(PortError::Failed {
            port: "git",
            message: format!("{repo}: {from} and {to} are compared in yardd's own clone"),
        })
    }

    /// Whether the worktree's head holds a commit that main, as the clone
    /// last fetched it (`origin/<main>`), lacks: the branch has something to
    /// push and review. No fetch.
    fn ahead_of_main(&self, worktree: &Worktree) -> Result<bool, PortError>;

    /// Whether `ancestor` is in the history of `descendant`. Fetches the
    /// ticket's branch from the remote first, so a commit someone pushed to
    /// it from outside is known here.
    fn is_ancestor(
        &self,
        worktree: &Worktree,
        ancestor: &CommitSha,
        descendant: &CommitSha,
    ) -> Result<bool, PortError>;

    /// The worktree of edit job `job` of `yard job run --edit` (harness.md,
    /// Edit mode): a new branch `job/<id>` from `base` on the remote, fresh
    /// from a fetch, in its own directory beside the repo's lane worktrees,
    /// with no credential helper of its own: the job never pushes. Refused when the
    /// branch is already on the remote or the directory exists: a job's
    /// branch is never reused. Made on the service host: by yardd's clone
    /// in process, or by its credential-free runner through `RemoteGit`.
    fn job_worktree(&self, repo: &str, job: i64, base: &str) -> Result<Worktree, PortError> {
        Err(no_edit_jobs(repo, job, base))
    }

    /// Where [`Git::job_worktree`] makes edit job `job`'s worktree, without
    /// making or reading anything, so it can be recorded first.
    fn job_worktree_path(&self, repo: &str, job: i64) -> Result<PathBuf, PortError> {
        Err(no_edit_jobs(repo, job, ""))
    }

    /// Commit what edit job `job` left uncommitted in its worktree of
    /// `repo`, under `message`, and push its branch to the remote as a new
    /// branch, from the service host's protected clone (the worker's bare
    /// repo when remote). Never forced: a create-only push that fails
    /// when the remote branch is there. The in-process adapter accepts an
    /// earlier push at the same commit; the worker refuses every existing
    /// remote job branch. A branch with no commit beyond `base` is not pushed.
    fn push_job(
        &self,
        repo: &str,
        job: i64,
        base: &str,
        _message: &str,
    ) -> Result<JobPush, PortError> {
        Err(no_edit_jobs(repo, job, base))
    }

    /// Run an edit gate on the runner owning this job's worktree.
    fn run_job_gate(
        &self,
        repo: &str,
        job: i64,
        _gate: &str,
        _timeout: std::time::Duration,
    ) -> Result<crate::store::GateResult, PortError> {
        Err(no_edit_jobs(repo, job, ""))
    }

    /// Delete edit job `job`'s worktree and everything in it; its branch
    /// stays, local and pushed. One already gone is removed with success.
    fn remove_job_worktree(&self, repo: &str, job: i64) -> Result<(), PortError> {
        Err(no_edit_jobs(repo, job, ""))
    }

    /// Delete the ticket's worktree and everything in it, build output
    /// included, and return the worktree that was removed. The branch is
    /// kept. The worktree's path and branch depend only on the repo and the
    /// ticket, so this needs no record of having made it: a worktree that
    /// does not exist, or is already gone, is removed with success.
    fn remove_worktree(&self, repo: &str, ticket: TicketId) -> Result<Worktree, PortError>;

    /// Delete the ticket's scratch checkout ([`Git::scratch_checkout`]) and
    /// its Git registration, and nothing else: the ticket's own worktree and
    /// branch stay, as a returned ticket's do. One that does not exist is
    /// removed with success.
    fn remove_scratch_checkout(&self, repo: &str, ticket: TicketId) -> Result<(), PortError>;

    /// Delete the build output in the ticket's worktree, found by repo and
    /// ticket: each of `paths` (the repo's `park_clean`, relative to the
    /// worktree) that is a real directory, not a symlink, resolves inside
    /// the worktree, holds cargo's `CACHEDIR.TAG` at its top and has no
    /// tracked file under it. One that fails any of these is left whole and
    /// returned with why; one that does not exist is left out. With no
    /// `paths` (the repo set none), every directory named `target` that holds
    /// a `CACHEDIR.TAG` at any depth goes, each returned. The worktree,
    /// its other files, its git data and its branch stay. A worktree that
    /// does not exist clears nothing.
    fn clear_build(
        &self,
        repo: &str,
        ticket: TicketId,
        paths: Option<&[String]>,
    ) -> Result<Vec<ClearedPath>, PortError>;

    /// Delete the ticket's branch on the remote and return its name. Found by
    /// repo and ticket, like [`Git::remove_worktree`]. A moved ticket's work
    /// is on `imported`, its own remote branch: that one is deleted, even
    /// when no worktree was ever made and so nothing maps the ticket's
    /// branch to it. A branch already gone from the remote is removed with
    /// success. If the branch or its WIP ref moves after inspection, it is
    /// kept and the error names its new commit; retries retain the inspected
    /// tip rather than adopting the new one. The local branch is kept.
    fn delete_branch(
        &self,
        repo: &str,
        ticket: TicketId,
        imported: Option<&str>,
    ) -> Result<String, PortError>;

    /// The ticket's worktree's head and uncommitted paths, found by repo and
    /// ticket. `None` when it has no worktree. Makes nothing.
    fn state(&self, repo: &str, ticket: TicketId) -> Result<Option<WorktreeState>, PortError>;

    /// Save the ticket's worktree as it stands, uncommitted and untracked
    /// files included and ignored ones left out, as one commit on top of
    /// its head made through a temporary index, and push that commit to
    /// [`closed_ref`] on the remote. The branch, the index and the files do
    /// not move. `None` when the ticket has no worktree: nothing to save.
    fn save_closed(&self, repo: &str, ticket: TicketId) -> Result<Option<CommitSha>, PortError>;

    /// Delete [`closed_ref`] from the remote. A ref already gone is deleted
    /// with success. A moved ref is kept and reported, including on retry.
    fn delete_closed(&self, repo: &str, ticket: TicketId) -> Result<(), PortError>;

    /// The commit [`Git::save_closed`] would push now, made as it makes it
    /// and pushed nowhere, with every workflow file at it, at the head of the
    /// remote branch the worktree pushes to (fetched first) and at the newest
    /// commit of main its head descends from: the push step's compare, for a
    /// close (parks.md section 3b). `None` when the ticket has no worktree.
    fn closed_workflows(
        &self,
        repo: &str,
        ticket: TicketId,
    ) -> Result<Option<ClosedWorkflows>, PortError> {
        let _ = (repo, ticket);
        Err(PortError::Failed {
            port: "git",
            message: "this git adapter cannot read what a close would save".to_string(),
        })
    }

    /// A git bundle, as its bytes, holding one ref, [`bundle::bundle_ref`]
    /// of the ticket, at `commit`, written in the ticket's worktree on the
    /// host that holds it: what `yard park bundle` hands the taker of a
    /// `workflow_edit` park (parks.md section 3b). It leaves out what the
    /// base branch held when the clone last fetched it. An error when the
    /// worktree does not hold `commit`.
    ///
    /// [`bundle::bundle_ref`]: live::bundle::bundle_ref
    fn bundle_commit(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<Vec<u8>, PortError> {
        let _ = (repo, ticket, commit);
        Err(PortError::Failed {
            port: "git",
            message: "this git adapter cannot write a bundle".to_string(),
        })
    }

    /// Put `saved`, the ticket's head saved under the [`wip_ref`] of its own
    /// branch, on the remote branch `branch`, from the repo's clone and with
    /// no worktree (move.md section 8). Never forces: a branch that holds
    /// `saved` already is left alone and gives false, and one that has moved
    /// past it on another path fails. A branch whose head is beside `saved`
    /// (the same first parent) gets a merge of the two, as a worktree's push
    /// does (parks.md, "A head beside the remote head"). True when it pushed.
    fn push_saved(
        &self,
        _repo: &str,
        _ticket: TicketId,
        _saved: &CommitSha,
        _branch: &str,
    ) -> Result<bool, PortError> {
        Err(PortError::Failed {
            port: "git",
            message: "this git adapter cannot push a saved head".to_string(),
        })
    }

    /// Keep `commit`, the head of a push held `workflow_edit`, in yardd's
    /// own clone of `repo` as [`parked_ref`] of `branch`, so a role pushes
    /// it from yardd's host and never needs the lane's (parks.md section 3b,
    /// D-816-1). A lane host's worker sends it as a bundle over its
    /// connection; nothing is pushed anywhere. Returns the path of yardd's
    /// clone, where the ref is.
    fn save_parked(
        &self,
        _repo: &str,
        ticket: TicketId,
        _commit: &CommitSha,
        _branch: &str,
    ) -> Result<PathBuf, PortError> {
        Err(PortError::Failed {
            port: "git",
            message: format!("this git adapter cannot keep {ticket}'s parked head"),
        })
    }

    /// Keep the save of `worktree`, which the remote refused for a workflow
    /// edit, in yardd's own clone of `repo` as [`kept_ref`] of its branch: a
    /// move or a lost host starts from it ([`Start::Kept`]). A lane host's
    /// worker sends it as a bundle; nothing is pushed anywhere. Returns the
    /// commit kept.
    fn keep_refused_save(
        &self,
        _repo: &str,
        ticket: TicketId,
        _worktree: &Worktree,
    ) -> Result<CommitSha, PortError> {
        Err(PortError::Failed {
            port: "git",
            message: format!("this git adapter cannot keep {ticket}'s save"),
        })
    }

    /// Delete [`parked_ref`] of `branch` from yardd's own clone of `repo`;
    /// with `commit`, only while the ref holds it. A ref or clone already
    /// gone is deleted with success.
    fn delete_parked(
        &self,
        _repo: &str,
        _branch: &str,
        _commit: Option<&CommitSha>,
    ) -> Result<(), PortError> {
        Ok(())
    }

    /// `yard park bundle` (parks.md section 3b): the commit `outgoing` names
    /// in the ticket's worktree on its host, written by the runner as a git
    /// bundle holding the one ref [`live::bundle::bundle_ref`], as the
    /// worker's push step has it written (identities.md, ticket 16). Writes
    /// no other ref and pushes nothing. `None` only for
    /// [`live::bundle::Outgoing::Closed`] with no worktree.
    fn park_bundle(
        &self,
        _repo: &str,
        ticket: TicketId,
        _outgoing: live::bundle::Outgoing,
    ) -> Result<Option<live::bundle::Bundled>, PortError> {
        Err(PortError::Failed {
            port: "git",
            message: format!("this git adapter cannot bundle {ticket}'s commit"),
        })
    }
}
