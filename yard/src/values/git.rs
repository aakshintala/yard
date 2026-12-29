//! Passive git records and exact reference names. Git effects stay in the port.

use super::ids::{CommitSha, TicketId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What `Git::push_job` pushed for an edit job (harness.md, Edit mode).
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

/// A file of a directory read from git: its name and its text.
pub(crate) type DirFile = (String, String);

/// A ticket's checkout and the branch it is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
}

/// What `Git::commit_patch` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchCommit {
    Committed(CommitSha),
    /// The branch already holds the patch: nothing was committed.
    AlreadyIn,
    /// Git's reason; nothing was changed.
    DoesNotApply(String),
}

/// What `Git::push_empty` found or left at the remote branch's head.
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
    /// A merge left in progress. `main` is the commit being merged and
    /// `paths` names the original conflicts for a new merge. When resuming
    /// an open merge, paths are empty: its files may already hold unsaved
    /// resolutions and must not be mechanically replaced. `Git::abort_merge`
    /// drops the merge.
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

/// What `Git::workflow_files` read: the remote branch's head it compared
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
/// `Git::save_closed` would push and the workflow files at it, against
/// the remote branch's head and the base branch (parks.md section 3b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedWorkflows {
    pub(crate) commit: CommitSha,
    pub(crate) files: Vec<WorkflowFile>,
}

/// One `park_clean` path a `Git::clear_build` looked at, present in the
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

/// Where `Git::locate` starts a worktree from (parks.md section 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "from", content = "commit")]
pub enum Start {
    /// The newer of the branch's head and the ticket's [`wip_ref`]; a local
    /// ticket branch that already holds it is kept.
    Wip,
    /// As [`Start::Wip`], but the newest save is this commit, which the
    /// remote refused for a workflow edit: it is kept under [`kept_ref`]
    /// (`Git::keep_refused_save`) and stands in for the wip ref.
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

/// Which commit a bundle carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outgoing {
    /// The worktree's head, for `Git::push`.
    Head,
    /// What `Git::save_wip` saves.
    Wip,
    /// What `Git::save_closed` saves; nothing when there is no worktree.
    Closed,
    /// A commit the worktree already holds, which a close parked for its
    /// taker recorded (`close.held`): the park gives that commit, not a new
    /// snapshot of the worktree.
    Commit(CommitSha),
}
