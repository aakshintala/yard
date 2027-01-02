//! Pushes and remote deletes that never run where a lane can write
//! (identities.md, section 5 and ticket 16).
//!
//! A job can plant a hook, an `fsmonitor` command, a credential helper or a
//! rewritten URL in its worktree's git config, or through the worktree in its
//! clone's, and git runs it with whatever token is in its environment. So a
//! lane host's worker splits each write in two:
//!
//! - The runner, with the lane's read-only token, writes the commit to send
//!   as a bundle file in the worktree ([`LiveGit::bundle`]) and replies with
//!   its bytes.
//! - The worker keeps one bare repository per repo under a root only its
//!   user can write. It checks the bundle holds exactly the commit it was
//!   told of, fetches it from the bundle, which runs nothing of the lane's,
//!   and pushes by refspec from there with its own token
//!   ([`LiveGit::push_bundled`]). It deletes remote refs from there too.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

use super::{LiveGit, REMOTE, failed, repo_path};
use crate::ports::PortError;
use crate::ports::git::{Git, Worktree, kept_ref, parked_ref};
use crate::types::{CommitSha, TicketId};

mod format;
mod jobs;

pub use crate::values::git::Outgoing;

/// The runner's reply to a `bundle` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundled {
    pub(crate) commit: CommitSha,
    /// For [`Outgoing::Head`]: the remote branch the local one tracks, as
    /// the worktree's config says. A lane can write that config, so the
    /// worker never pushes where this names: it checks it against the branch
    /// yardd imported the ticket on, and refuses a push that differs.
    pub(crate) target: Option<String>,
    /// The bundle file, base64; `None` when `commit` is already in the base
    /// branch as the clone last fetched it, so there is nothing to carry, or
    /// when the bundle was kept to be read in parts (`bytes`).
    pub(crate) bundle: Option<String>,
    /// For a bundle kept to be read in parts ([`LiveGit::bundle_kept`]): its
    /// size. [`LiveGit::bundle_part`] reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) bytes: Option<u64>,
}

/// The reply to a `bundle_part` call: up to its `max` bytes of a kept
/// bundle from its `offset`, base64, and whether they reach its end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BundlePart {
    pub(crate) data: String,
    pub(crate) eof: bool,
}

/// The most of a kept bundle one `bundle_part` reply carries: 4 MiB, about
/// 5.6 MiB as base64, well under a worker line's cap (worker.md section 2).
pub(crate) const BUNDLE_PART_MAX: u64 = 4 << 20;

/// The file a bundle kept to be read in parts is written to, in the
/// worktree's git dir.
const KEPT: &str = "yard-bundle-parts";

/// Where the worker's push goes.
pub(crate) enum PushTo {
    /// The ticket's own branch `yard/t-<n>`.
    Branch(String),
    /// The remote branch yardd imported the ticket on: only a fast-forward
    /// of its head as just fetched, never the base branch, and never a
    /// branch the remote no longer has.
    Imported(String),
    /// A ref of yard's own, replaced whatever it held.
    Forced(String),
}

/// The one ref a ticket's bundle holds.
pub(crate) fn bundle_ref(ticket: TicketId) -> String {
    format!("refs/yard/bundle/{ticket}")
}

/// Where the worker fetches a bundle to in its own repository.
fn incoming_ref(ticket: TicketId) -> String {
    format!("refs/yard/incoming/{ticket}")
}

/// The repo whose lane worktree is `worktree`, from its path under
/// `worktrees`: `<worktrees>/<owner>/<name>/t-<n>`, for `ticket`.
pub(crate) fn repo_of(
    worktrees: &Path,
    worktree: &Worktree,
    ticket: TicketId,
) -> Result<String, PortError> {
    let relative = worktree.path.strip_prefix(worktrees).ok();
    let parts: Vec<&str> = relative
        .map(|relative| relative.iter().filter_map(|part| part.to_str()).collect())
        .unwrap_or_default();
    match parts.as_slice() {
        [owner, name, last] if *last == ticket.to_string() => {
            let repo = format!("{owner}/{name}");
            repo_path(&repo)?;
            Ok(repo)
        }
        _ => Err(not_a_worktree(worktrees, worktree)),
    }
}

fn is_sha(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_hexdigit())
}

fn not_a_worktree(worktrees: &Path, worktree: &Worktree) -> PortError {
    failed(format!(
        "{} is not a lane worktree under {}",
        worktree.path.display(),
        worktrees.display()
    ))
}

impl LiveGit {
    /// The runner's half: the commit `outgoing` names in `ticket`'s worktree
    /// of `repo`, written as a bundle that holds the one ref
    /// [`bundle_ref`]. It leaves out what the base branch held when the
    /// clone last fetched it, which the worker's repository has too. `None`
    /// only for [`Outgoing::Closed`] with no worktree. With `whole`, a commit
    /// the base branch holds still comes as a bundle (of all its history),
    /// for a taker's clone that may not have it. With `entire`, the bundle
    /// leaves nothing out, for a clone that may lack what the base branch
    /// held here.
    pub(crate) fn bundle_with(
        &self,
        repo: &str,
        ticket: TicketId,
        outgoing: Outgoing,
        whole: bool,
        entire: bool,
    ) -> Result<Option<Bundled>, PortError> {
        self.bundle_into(repo, ticket, outgoing, whole, entire, false)
    }

    /// [`LiveGit::bundle_with`], whole, but the bundle is kept in a file and
    /// the reply names its size (`bytes`) in place of its bytes: one reply
    /// over a worker's connection could pass the cap on a line, so yardd
    /// reads it in parts ([`LiveGit::bundle_part`]). A later call replaces
    /// the file; the read of its last part removes it.
    pub(crate) fn bundle_kept(
        &self,
        repo: &str,
        ticket: TicketId,
        outgoing: Outgoing,
    ) -> Result<Option<Bundled>, PortError> {
        self.bundle_into(repo, ticket, outgoing, true, false, true)
    }

    /// Up to `max` bytes (at most [`BUNDLE_PART_MAX`]) from `offset` of the
    /// bundle [`LiveGit::bundle_kept`] kept for `ticket`. The part that
    /// reaches the end removes the file.
    pub(crate) fn bundle_part(
        &self,
        repo: &str,
        ticket: TicketId,
        offset: u64,
        max: u64,
    ) -> Result<BundlePart, PortError> {
        use std::io::{Read, Seek, SeekFrom};
        let worktree = self.located(&repo_path(repo)?, ticket);
        let path = &worktree.path;
        if !path.exists() {
            return Err(failed(format!("{ticket} has no worktree on this host")));
        }
        let git_dir = PathBuf::from(self.git(path, &["rev-parse", "--absolute-git-dir"])?);
        let file = git_dir.join(KEPT);
        let io = |error: std::io::Error| failed(format!("{}: {error}", file.display()));
        let mut opened = fs::File::open(&file).map_err(io)?;
        let len = opened.metadata().map_err(io)?.len();
        opened.seek(SeekFrom::Start(offset)).map_err(io)?;
        let mut data = Vec::new();
        opened
            .take(max.min(BUNDLE_PART_MAX))
            .read_to_end(&mut data)
            .map_err(io)?;
        let eof = offset + data.len() as u64 >= len;
        if eof {
            let _ = fs::remove_file(&file);
        }
        Ok(BundlePart {
            data: STANDARD.encode(&data),
            eof,
        })
    }

    /// [`LiveGit::bundle_with`]; with `keep`, as [`LiveGit::bundle_kept`].
    fn bundle_into(
        &self,
        repo: &str,
        ticket: TicketId,
        outgoing: Outgoing,
        whole: bool,
        entire: bool,
        keep: bool,
    ) -> Result<Option<Bundled>, PortError> {
        let worktree = self.located(&repo_path(repo)?, ticket);
        let path = &worktree.path;
        if matches!(outgoing, Outgoing::Closed | Outgoing::Commit(_)) && !path.exists() {
            return Ok(None);
        }
        let commit = match outgoing {
            Outgoing::Head => self.head(path)?,
            Outgoing::Wip => self.wip_commit(&worktree)?,
            Outgoing::Closed => {
                let snapshot = self.closed_commit(&worktree, ticket)?;
                let Some(commit) = self.prepare_closed(&worktree, ticket, &snapshot)? else {
                    return Ok(None);
                };
                commit
            }
            Outgoing::Commit(ref commit) => {
                if commit.0.is_empty()
                    || !commit.0.chars().all(|c| c.is_ascii_hexdigit())
                    || !self.exists(path, &commit.0)?
                {
                    return Err(failed(format!(
                        "{ticket}'s worktree does not hold commit {}",
                        commit.0
                    )));
                }
                commit.clone()
            }
        };
        let target = match outgoing {
            Outgoing::Head => self.tracked(path, &worktree.branch)?,
            _ => None,
        };
        let base = format!("refs/remotes/{REMOTE}/{}", self.main);
        let have = self.exists(path, &base)?;
        let held = have && self.contains(path, &commit.0, &base)?;
        if held && !whole && !entire {
            return Ok(Some(Bundled {
                commit,
                target,
                bundle: None,
                bytes: None,
            }));
        }
        let git_dir = PathBuf::from(self.git(path, &["rev-parse", "--absolute-git-dir"])?);
        let file = git_dir.join(if keep { KEPT } else { "yard-bundle" });
        let name = bundle_ref(ticket);
        let written = {
            // The ref is in the clone, which every lane of the repo shares.
            let _clone = self.lock_clone_of(&worktree)?;
            self.git(path, &["update-ref", &name, &commit.0])?;
            let file = super::path_text(&file)?;
            let mut args = vec!["bundle", "create", "--quiet", file, name.as_str()];
            if have && !held && !entire {
                args.extend(["--not", base.as_str()]);
            }
            let written = self.git(path, &args);
            let deleted = self.git(path, &["update-ref", "-d", &name]);
            written.and(deleted)
        };
        if keep {
            let bytes = written
                .and_then(|_| {
                    fs::metadata(&file)
                        .map_err(|error| failed(format!("{}: {error}", file.display())))
                })
                .inspect_err(|_| {
                    let _ = fs::remove_file(&file);
                })?
                .len();
            return Ok(Some(Bundled {
                commit,
                target,
                bundle: None,
                bytes: Some(bytes),
            }));
        }
        let read = written.and_then(|_| {
            fs::read(&file).map_err(|error| failed(format!("{}: {error}", file.display())))
        });
        let _ = fs::remove_file(&file);
        Ok(Some(Bundled {
            commit,
            target,
            bundle: Some(STANDARD.encode(read?)),
            bytes: None,
        }))
    }

    /// [`Git::bundle_commit`]: `commit`, which the ticket's worktree of
    /// `repo` must hold, as a bundle with the one ref [`bundle_ref`] at it,
    /// leaving out what the base branch held when the clone last fetched
    /// it. Nothing is pushed: the taker of a `workflow_edit` park fetches
    /// it into its own clone (parks.md section 3b).
    pub(crate) fn bundle_of(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<Vec<u8>, PortError> {
        let worktree = self.located(&repo_path(repo)?, ticket);
        let path = &worktree.path;
        if !path.exists() {
            return Err(failed(format!("{ticket} has no worktree on this host")));
        }
        if commit.0.is_empty()
            || !commit.0.chars().all(|c| c.is_ascii_hexdigit())
            || !self.exists(path, &commit.0)?
        {
            return Err(failed(format!(
                "{ticket}'s worktree does not hold commit {}",
                commit.0
            )));
        }
        let base = format!("refs/remotes/{REMOTE}/{}", self.main);
        let have = self.exists(path, &base)? && !self.contains(path, &commit.0, &base)?;
        let git_dir = PathBuf::from(self.git(path, &["rev-parse", "--absolute-git-dir"])?);
        let file = git_dir.join("yard-park-bundle");
        let name = bundle_ref(ticket);
        {
            let _clone = self.lock_clone_of(&worktree)?;
            self.git(path, &["update-ref", &name, &commit.0])?;
            let file_text = super::path_text(&file)?;
            let mut args = vec!["bundle", "create", "--quiet", file_text, name.as_str()];
            if have {
                args.extend(["--not", base.as_str()]);
            }
            let written = self.git(path, &args);
            let deleted = self.git(path, &["update-ref", "-d", &name]);
            // Read and remove the file under the lock too: the next request
            // for this ticket writes the same file.
            let read = written.and(deleted).and_then(|_| {
                fs::read(&file).map_err(|error| failed(format!("{}: {error}", file.display())))
            });
            let _ = fs::remove_file(&file);
            read
        }
    }

    /// The worker's half, on an adapter whose `clones` root is the worker's
    /// own root of bare repositories and whose token is the worker's. Under
    /// the bare repository's lock, which a delete of the ticket's branch
    /// takes too, ask `source` for the bundle and where it goes, fetch the
    /// bundle into the bare repository and push its commit there. `source`
    /// runs only once the lock is held, so whatever it checks (the
    /// connection, the ticket's tombstone) is checked after any wait for
    /// another ticket's push, and no delete runs between it and the push.
    /// The bundle must hold exactly one ref, [`bundle_ref`] of `ticket`, at
    /// `bundled.commit`; anything else is refused. `None` when `source` has
    /// nothing to push.
    pub(crate) fn push_bundled(
        &self,
        repo: &str,
        ticket: TicketId,
        source: impl FnOnce() -> Result<Option<(Bundled, PushTo)>, PortError>,
    ) -> Result<Option<CommitSha>, PortError> {
        let relative = repo_path(repo)?;
        let _bare = self.lock_clone(&relative)?;
        let Some((bundled, to)) = source()? else {
            return Ok(None);
        };
        let commit = &bundled.commit.0;
        let bare = self.bare_repo_for_commit(repo, commit)?;
        // The remote's heads first: the bundle leaves out what the base
        // branch holds, and a push to a branch checks against its head now.
        let heads = format!("+refs/heads/*:refs/remotes/{REMOTE}/*");
        self.fetch_bare(&bare, &["fetch", "--quiet", "--prune", REMOTE, &heads])?;
        match &bundled.bundle {
            Some(data) => self.fetch_bundle(&bare, ticket, commit, data, true)?,
            None if self.exists(&bare, commit)? => {}
            None => {
                return Err(failed(format!(
                    "{repo}: {commit} came with no bundle and is not on the remote"
                )));
            }
        }
        match to {
            PushTo::Forced(reference) => {
                let refspec = format!("+{commit}:{reference}");
                self.git(&bare, &["push", "--quiet", REMOTE, &refspec])?;
            }
            PushTo::Branch(branch) => {
                let refspec = format!("{commit}:refs/heads/{branch}");
                self.git(&bare, &["push", "--quiet", REMOTE, &refspec])?;
            }
            PushTo::Imported(target) => self.push_imported(&bare, commit, &target)?,
        }
        let _ = self.git(&bare, &["update-ref", "-d", &incoming_ref(ticket)]);
        Ok(Some(bundled.commit))
    }

    /// Check the bundle `data` holds `ticket`'s one ref at `commit`, then
    /// fetch it into `bare`. Fetching a bundle reads data: nothing of the
    /// lane's runs.
    fn fetch_bundle(
        &self,
        bare: &Path,
        ticket: TicketId,
        commit: &str,
        data: &str,
        repair: bool,
    ) -> Result<(), PortError> {
        self.fetch_named_bundle(
            bare,
            &ticket.to_string(),
            &bundle_ref(ticket),
            &incoming_ref(ticket),
            commit,
            (data, repair),
        )
    }

    fn fetch_named_bundle(
        &self,
        bare: &Path,
        label: &str,
        reference: &str,
        incoming: &str,
        commit: &str,
        bundle: (&str, bool),
    ) -> Result<(), PortError> {
        let (data, repair) = bundle;
        let ticket = label;
        let bytes = STANDARD
            .decode(data)
            .map_err(|error| failed(format!("the bundle for {ticket} is not base64: {error}")))?;
        let dir = self.clones.join(".bundles");
        fs::create_dir_all(&dir).map_err(|error| failed(format!("{}: {error}", dir.display())))?;
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let file = dir.join(format!("{ticket}-{}-{n}.bundle", std::process::id()));
        fs::write(&file, bytes).map_err(|error| failed(format!("{}: {error}", file.display())))?;
        let fetched = (|| {
            let text = super::path_text(&file)?;
            let heads = self.git(bare, &["bundle", "list-heads", text])?;
            let expected = format!("{commit} {reference}");
            if heads.lines().map(str::trim).collect::<Vec<_>>() != [expected.as_str()] {
                return Err(failed(format!(
                    "the bundle for {ticket} must hold only {expected}; it holds: {}",
                    heads.lines().collect::<Vec<_>>().join(", ")
                )));
            }
            let refspec = format!("+{reference}:{incoming}");
            let args = ["fetch", "--quiet", text, &refspec];
            if repair {
                self.fetch_bare(bare, &args)?;
            } else {
                self.git(bare, &args)?;
            }
            let got = self.git(bare, &["rev-parse", incoming])?;
            match got == commit {
                true => Ok(()),
                false => Err(failed(format!(
                    "the bundle for {ticket} gave {got}, not {commit}"
                ))),
            }
        })();
        let _ = fs::remove_file(&file);
        fetched
    }

    /// Push `commit` to the imported branch `target`: only as a
    /// fast-forward of that branch's head as just fetched, leased on that
    /// head, and never to the base branch. A branch the remote no longer has
    /// is never made again: the push fails with [`PortError::BranchMissing`].
    fn push_imported(&self, bare: &Path, commit: &str, target: &str) -> Result<(), PortError> {
        if target == self.main {
            return Err(failed(format!(
                "the ticket's branch is imported on the base branch {target}: refusing to push there"
            )));
        }
        let gone = || PortError::BranchMissing {
            port: "git",
            message: format!("the branch `{target}` is not on the remote"),
        };
        let seen = format!("refs/remotes/{REMOTE}/{target}");
        if !self.exists(bare, &seen)? {
            return Err(gone());
        }
        let seen = self.git(bare, &["rev-parse", &seen])?;
        if !self.contains(bare, &seen, commit)? {
            return Err(failed(format!(
                "pushing {commit} to {target} is not a fast-forward of {seen}"
            )));
        }
        let heads = format!("refs/heads/{target}");
        let lease = format!("--force-with-lease={heads}:{seen}");
        let refspec = format!("{commit}:{heads}");
        let args = ["push", "--quiet", &lease, REMOTE, &refspec];
        let push = self.run(bare, &args)?;
        if push.success {
            return Ok(());
        }
        if self
            .git(bare, &["ls-remote", "--heads", REMOTE, &heads])?
            .is_empty()
        {
            return Err(gone());
        }
        Err(push.failure(&args))
    }

    /// [`Git::save_parked`] for a lane on yardd's own host: its worktree
    /// shares the objects of yardd's clone, so the ref is set there.
    pub(super) fn keep_parked(
        &self,
        repo: &str,
        commit: &CommitSha,
        branch: &str,
    ) -> Result<PathBuf, PortError> {
        let relative = repo_path(repo)?;
        let _clone = self.lock_clone(&relative)?;
        let clone = self.clones.join(&relative);
        if !is_sha(&commit.0) || !self.exists(&clone, &commit.0)? {
            return Err(failed(format!("{repo}: no commit {} to keep", commit.0)));
        }
        self.git(&clone, &["update-ref", &parked_ref(branch), &commit.0])?;
        Ok(clone)
    }

    /// yardd's half of [`Git::save_parked`] for a lane on another host:
    /// fetch the bundle its worker sent into yardd's own clone of `repo`
    /// (a bare one is made when yardd has none) and point [`parked_ref`] of
    /// `branch` at its commit. The bundle is checked as a push's is:
    /// exactly [`bundle_ref`] of `ticket`, at `bundled.commit`.
    pub(crate) fn receive_parked(
        &self,
        repo: &str,
        ticket: TicketId,
        branch: &str,
        bundled: &Bundled,
    ) -> Result<PathBuf, PortError> {
        self.receive_as(repo, ticket, &parked_ref(branch), bundled)
    }

    /// [`LiveGit::receive_parked`] for [`Git::keep_refused_save`]: the ref is
    /// [`kept_ref`] of `branch`.
    pub fn receive_kept(
        &self,
        repo: &str,
        ticket: TicketId,
        branch: &str,
        bundled: &Bundled,
    ) -> Result<PathBuf, PortError> {
        self.receive_as(repo, ticket, &kept_ref(branch), bundled)
    }

    fn receive_as(
        &self,
        repo: &str,
        ticket: TicketId,
        name: &str,
        bundled: &Bundled,
    ) -> Result<PathBuf, PortError> {
        let relative = repo_path(repo)?;
        let _clone = self.lock_clone(&relative)?;
        let clone = self.clones.join(&relative);
        let clone = match clone.exists() {
            true => clone,
            false => self.bare_repo(repo)?,
        };
        let commit = &bundled.commit.0;
        match &bundled.bundle {
            Some(data) => self.fetch_bundle(&clone, ticket, commit, data, false)?,
            None if self.exists(&clone, commit)? => {}
            None => {
                return Err(failed(format!(
                    "{repo}: {commit} came with no bundle and yardd's clone lacks it"
                )));
            }
        }
        let set = self.git(&clone, &["update-ref", name, commit]);
        let _ = self.git(&clone, &["update-ref", "-d", &incoming_ref(ticket)]);
        set?;
        Ok(clone)
    }

    /// Whether yardd keeps `commit` as [`kept_ref`] of `branch`.
    pub fn keeps(&self, repo: &str, branch: &str, commit: &CommitSha) -> Result<bool, PortError> {
        let clone = self.clones.join(repo_path(repo)?);
        let name = kept_ref(branch);
        Ok(clone.exists()
            && self.exists(&clone, &name)?
            && self.git(&clone, &["rev-parse", &name])? == commit.0)
    }

    /// The kept save `commit` as yardd sends it to a lane host: a bundle of
    /// [`bundle_ref`] of `ticket`, leaving out what the base branch holds.
    pub fn bundle_save(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
    ) -> Result<String, PortError> {
        // A smaller bundle when it works, and a whole one when not.
        let _ = self.refresh_base(repo);
        let relative = repo_path(repo)?;
        let _clone = self.lock_clone(&relative)?;
        let clone = self.clones.join(&relative);
        let base = format!("refs/remotes/{REMOTE}/{}", self.main);
        let thin = self.exists(&clone, &base)? && !self.contains(&clone, &commit.0, &base)?;
        let dir = self.clones.join(".bundles");
        fs::create_dir_all(&dir).map_err(|error| failed(format!("{}: {error}", dir.display())))?;
        let file = dir.join(format!("{ticket}-{}-kept.bundle", std::process::id()));
        let name = bundle_ref(ticket);
        self.git(&clone, &["update-ref", &name, &commit.0])?;
        let text = super::path_text(&file)?;
        let mut args = vec!["bundle", "create", "--quiet", text, name.as_str()];
        if thin {
            args.extend(["--not", base.as_str()]);
        }
        let written = self.git(&clone, &args);
        let deleted = self.git(&clone, &["update-ref", "-d", &name]);
        let read = written.and(deleted).and_then(|_| {
            fs::read(&file).map_err(|error| failed(format!("{}: {error}", file.display())))
        });
        let _ = fs::remove_file(&file);
        Ok(STANDARD.encode(read?))
    }

    /// The runner's half of a start from a kept save: take `commit` into the
    /// lane's clone as [`kept_ref`] of the ticket's branch, from the remote's
    /// heads or from `bundle`. `false` when it needs a bundle.
    pub fn receive_save(
        &self,
        repo: &str,
        ticket: TicketId,
        commit: &CommitSha,
        bundle: Option<&str>,
    ) -> Result<bool, PortError> {
        let relative = repo_path(repo)?;
        let _clone = self.lock_clone(&relative)?;
        let clone = self.clones.join(&relative);
        if !is_sha(&commit.0) {
            return Err(failed(format!("{repo}: {} is no commit", commit.0)));
        }
        if !self.exists(&clone, &commit.0)? {
            let heads = format!("+refs/heads/*:refs/remotes/{REMOTE}/*");
            self.git(&clone, &["fetch", "--quiet", REMOTE, &heads])?;
            if let Some(data) = bundle {
                self.fetch_bundle(&clone, ticket, &commit.0, data, false)?;
                let _ = self.git(&clone, &["update-ref", "-d", &incoming_ref(ticket)]);
            }
            if !self.exists(&clone, &commit.0)? {
                return Ok(false);
            }
        }
        let name = kept_ref(&format!("yard/{ticket}"));
        self.git(&clone, &["update-ref", &name, &commit.0])?;
        Ok(true)
    }

    /// Fetch the remote's heads into yardd's own clone of `repo` (a bare one
    /// is made when yardd has none), so a bundle that leaves out what the
    /// base branch held on the worker finds it here: the bundle then need
    /// not carry the whole history.
    pub(crate) fn refresh_base(&self, repo: &str) -> Result<(), PortError> {
        let relative = repo_path(repo)?;
        let _clone = self.lock_clone(&relative)?;
        let clone = self.clones.join(&relative);
        let clone = match clone.exists() {
            true => clone,
            false => self.bare_repo(repo)?,
        };
        let heads = format!("+refs/heads/*:refs/remotes/{REMOTE}/*");
        self.git(&clone, &["fetch", "--quiet", "--prune", REMOTE, &heads])?;
        Ok(())
    }

    /// [`Git::delete_parked`], in yardd's own clone of `repo`.
    pub(super) fn drop_parked(
        &self,
        repo: &str,
        branch: &str,
        commit: Option<&CommitSha>,
    ) -> Result<(), PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        // No clone, nothing kept: and the lock would make `clones/`.
        if !clone.exists() {
            return Ok(());
        }
        let _clone = self.lock_clone(&relative)?;
        // A close (no `commit`) removes the kept save too.
        let kept = kept_ref(branch);
        if commit.is_none() && self.exists(&clone, &kept)? {
            self.git(&clone, &["update-ref", "-d", &kept])?;
        }
        let name = parked_ref(branch);
        if !self.exists(&clone, &name)? {
            return Ok(());
        }
        if let Some(commit) = commit
            && self.git(&clone, &["rev-parse", &name])? != commit.0
        {
            return Ok(());
        }
        self.git(&clone, &["update-ref", "-d", &name])?;
        Ok(())
    }

    /// The worker's [`Git::delete_branch`], from its bare repository: the
    /// branch is `imported` when the ticket took one, else its own. Under the
    /// repository's lock, so it never runs between a push's fetch and the
    /// push itself.
    pub(crate) fn delete_bare_branch(
        &self,
        repo: &str,
        ticket: TicketId,
        imported: Option<&str>,
    ) -> Result<String, PortError> {
        let _bare = self.lock_clone(&repo_path(repo)?)?;
        self.bare_repo(repo)?;
        // A bare repository has no branch config: with no `imported`, the
        // branch deleted is the ticket's own. `delete_branch` takes no lock.
        self.delete_branch(repo, ticket, imported)
    }

    /// The worker's [`Git::delete_closed`], from its bare repository.
    pub(crate) fn delete_bare_closed(&self, repo: &str, ticket: TicketId) -> Result<(), PortError> {
        {
            let _bare = self.lock_clone(&repo_path(repo)?)?;
            self.bare_repo(repo)?;
        }
        self.delete_closed(repo, ticket)
    }

    /// Fetch only in the worker-owned bare store. A failed fetch can expose
    /// empty loose files left by power loss. Keep them outside Git's object
    /// and ref namespaces, with their paths intact, before one retry.
    fn fetch_bare(&self, bare: &Path, args: &[&str]) -> Result<String, PortError> {
        let first = self.run(bare, args)?;
        let mut empty = Vec::new();
        let head = bare.join("HEAD");
        if fs::symlink_metadata(&head).is_ok_and(|m| m.is_file() && m.len() == 0) {
            empty.push(head.clone());
        }
        collect_empty(&bare.join("objects"), &mut empty, true)?;
        collect_empty(&bare.join("refs"), &mut empty, false)?;
        if empty.is_empty() {
            return if first.success {
                Ok(first.stdout.trim().to_string())
            } else {
                Err(first.failure(args))
            };
        }
        static REPAIR: AtomicU32 = AtomicU32::new(0);
        let root = bare.join("yard-repair");
        fs::create_dir_all(&root).map_err(|e| failed(format!("{}: {e}", root.display())))?;
        let saved = repair_dir(&root, std::process::id(), &REPAIR)?;
        for path in &empty {
            let relative = path.strip_prefix(bare).map_err(|e| failed(e.to_string()))?;
            let target = saved.join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| failed(format!("{}: {e}", parent.display())))?;
            }
            fs::rename(path, &target).map_err(|e| failed(format!("{}: {e}", path.display())))?;
            eprintln!(
                "git repair: moved {} to {}",
                path.display(),
                target.display()
            );
        }
        if empty.contains(&head) {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&head)
                .map_err(|e| failed(format!("{}: {e}", head.display())))?;
            writeln!(file, "ref: refs/heads/{}", self.main)
                .and_then(|()| file.sync_all())
                .map_err(|e| failed(format!("{}: {e}", head.display())))?;
        }
        // Git may have reported success while an ancestor object was empty.
        // A normal negotiation can omit it again, so request the whole pack.
        let mut retry = args.to_vec();
        retry.insert(1, "--refetch");
        self.git(bare, &retry).map_err(|error| {
            failed(format!(
                "fetch retry after preserving {} failed: {error}",
                empty
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })
    }

    /// The bare repository of `repo` under the `clones` root, made on first
    /// use with `origin` at `https://github.com/<repo>.git`. One already
    /// there keeps its own `origin`; one a stopped start left without an
    /// `origin` gets it. The caller holds its lock.
    fn bare_repo(&self, repo: &str) -> Result<PathBuf, PortError> {
        let path = self.clones.join(repo_path(repo)?);
        if !path.join("HEAD").is_file() {
            let parent = path.parent().unwrap_or(&self.clones);
            fs::create_dir_all(parent)
                .map_err(|error| failed(format!("{}: {error}", parent.display())))?;
            let text = super::path_text(&path)?;
            self.git(parent, &["init", "--quiet", "--bare", text])?;
        }
        // An empty HEAD makes even `remote get-url` refuse the repository.
        // Leave it for fetch_bare to preserve and restore under this lock.
        if fs::symlink_metadata(path.join("HEAD")).is_ok_and(|m| m.is_file() && m.len() == 0) {
            return Ok(path);
        }
        if !self.run(&path, &["remote", "get-url", REMOTE])?.success {
            let url = format!("https://github.com/{repo}.git");
            self.git(&path, &["remote", "add", REMOTE, &url])?;
        }
        Ok(path)
    }
}

fn repair_dir(root: &Path, pid: u32, sequence: &AtomicU32) -> Result<PathBuf, PortError> {
    loop {
        let n = sequence.fetch_add(1, Ordering::Relaxed);
        let candidate = root.join(format!("{pid}-{n}"));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(failed(format!("{}: {e}", candidate.display()))),
        }
    }
}

/// Collect empty regular refs, or loose objects in two-hex-digit directories.
/// Do not follow symlinks, and do not touch packs or other Git metadata.
fn collect_empty(dir: &Path, found: &mut Vec<PathBuf>, objects: bool) -> Result<(), PortError> {
    if !dir.exists() {
        return Ok(());
    }
    let entries = fs::read_dir(dir).map_err(|e| failed(format!("{}: {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| failed(format!("{}: {e}", dir.display())))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| failed(format!("{}: {e}", path.display())))?;
        if kind.is_dir() {
            if objects
                && entry.file_name().len() == 2
                && entry
                    .file_name()
                    .to_string_lossy()
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit())
            {
                let children =
                    fs::read_dir(&path).map_err(|e| failed(format!("{}: {e}", path.display())))?;
                for child in children {
                    let child = child.map_err(|e| failed(format!("{}: {e}", path.display())))?;
                    let name = child.file_name();
                    let meta = fs::symlink_metadata(child.path())
                        .map_err(|e| failed(format!("{}: {e}", child.path().display())))?;
                    if name.len() == 38
                        && name
                            .to_string_lossy()
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit())
                        && meta.is_file()
                        && meta.len() == 0
                    {
                        found.push(child.path());
                    }
                }
            } else if !objects {
                collect_empty(&path, found, false)?;
            }
        } else if !objects && kind.is_file() {
            let meta = entry
                .metadata()
                .map_err(|e| failed(format!("{}: {e}", path.display())))?;
            if meta.len() == 0 {
                found.push(path);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    mod edit_jobs;

    const TICKET: TicketId = TicketId(1);
    const REPO: &str = "example/widgets";

    fn run(dir: &Path, args: &[&str]) -> String {
        let output = crate::testing::command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// A remote with `main`, a lane's repo with two commits on top of it,
    /// and a worker whose bare repository of `example/widgets` pushes there.
    struct Stand {
        dir: PathBuf,
        lane: PathBuf,
        git: LiveGit,
        /// What `main` holds on the remote.
        base: String,
        /// The lane's two commits, oldest first.
        commits: [String; 2],
    }

    impl Stand {
        fn new(name: &str) -> Stand {
            let dir = crate::testing::temp_path(&format!("bundle-{name}"));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let remote = dir.join("remote.git");
            run(
                &dir,
                &[
                    "init",
                    "--quiet",
                    "--bare",
                    "-b",
                    "main",
                    remote.to_str().unwrap(),
                ],
            );
            let lane = dir.join("lane");
            run(
                &dir,
                &["init", "--quiet", "-b", "main", lane.to_str().unwrap()],
            );
            run(
                &lane,
                &["commit", "--quiet", "--allow-empty", "-m", "first"],
            );
            run(
                &lane,
                &["push", "--quiet", remote.to_str().unwrap(), "main"],
            );
            let base = run(&lane, &["rev-parse", "HEAD"]);
            run(&lane, &["commit", "--quiet", "--allow-empty", "-m", "one"]);
            let one = run(&lane, &["rev-parse", "HEAD"]);
            run(&lane, &["commit", "--quiet", "--allow-empty", "-m", "two"]);
            let two = run(&lane, &["rev-parse", "HEAD"]);
            let root = dir.join("bare");
            let bare = root.join("example/widgets");
            fs::create_dir_all(&bare).unwrap();
            run(&bare, &["init", "--quiet", "--bare"]);
            run(
                &bare,
                &["remote", "add", "origin", remote.to_str().unwrap()],
            );
            Stand {
                git: LiveGit::new(&root, &root),
                dir,
                lane,
                base,
                commits: [one, two],
            }
        }

        /// A bundle of `refs` as they point in the lane's repo, base64,
        /// leaving out what `main` holds.
        fn bundle(&self, refs: &[(&str, &str)]) -> String {
            let file = self.dir.join("made.bundle");
            let mut args = vec!["bundle", "create", "--quiet", file.to_str().unwrap()];
            for (name, commit) in refs {
                run(&self.lane, &["update-ref", name, commit]);
                args.push(name);
            }
            args.extend(["--not", self.base.as_str()]);
            run(&self.lane, &args);
            STANDARD.encode(fs::read(&file).unwrap())
        }

        fn push(&self, commit: &str, bundle: String) -> Result<(), PortError> {
            let bundled = Bundled {
                commit: CommitSha(commit.to_string()),
                target: None,
                bundle: Some(bundle),
                bytes: None,
            };
            let to = PushTo::Branch("yard/t-1".to_string());
            self.git
                .push_bundled("example/widgets", TICKET, || Ok(Some((bundled, to))))
                .map(drop)
        }

        fn remote_branch(&self) -> String {
            let remote = self.dir.join("remote.git");
            let output = crate::testing::command("git")
                .arg("-C")
                .arg(remote)
                .args([
                    "for-each-ref",
                    "--format=%(objectname)",
                    "refs/heads/yard/t-1",
                ])
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
    }

    impl Drop for Stand {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn pushes_bundle_to_sha256_remote_with_existing_sha1_clone() {
        let mut stand = Stand::new("sha256-remote");
        let bare = stand.dir.join("bare/example/widgets");
        let old_commit = stand.commits[1].clone();
        let old_bundle = stand.bundle(&[("refs/yard/bundle/t-1", &old_commit)]);
        assert!(stand.push(&"a".repeat(64), old_bundle).is_err());
        assert_eq!(
            run(&bare, &["rev-parse", "--show-object-format=storage"]),
            "sha1"
        );
        run(&bare, &["fetch", "--quiet", "origin", "main"]);
        run(&bare, &["update-ref", "-d", "refs/remotes/origin/main"]);
        run(&bare, &["update-ref", "refs/yard/parked/old", &stand.base]);
        let old_base = stand.base.clone();
        let remote = stand.dir.join("remote.git");
        fs::remove_dir_all(&remote).unwrap();
        fs::remove_dir_all(&stand.lane).unwrap();
        run(
            &stand.dir,
            &[
                "init",
                "--quiet",
                "--bare",
                "--object-format=sha256",
                "-b",
                "main",
                remote.to_str().unwrap(),
            ],
        );
        run(
            &stand.dir,
            &[
                "init",
                "--quiet",
                "--object-format=sha256",
                "-b",
                "main",
                stand.lane.to_str().unwrap(),
            ],
        );
        run(
            &stand.lane,
            &["commit", "--quiet", "--allow-empty", "-m", "base"],
        );
        run(
            &stand.lane,
            &["push", "--quiet", remote.to_str().unwrap(), "main"],
        );
        stand.base = run(&stand.lane, &["rev-parse", "HEAD"]);
        run(
            &stand.lane,
            &["commit", "--quiet", "--allow-empty", "-m", "work"],
        );
        let commit = run(&stand.lane, &["rev-parse", "HEAD"]);
        let bundle = stand.bundle(&[("refs/yard/bundle/t-1", &commit)]);
        let error = stand.push(&commit, bundle.clone()).unwrap_err().to_string();
        assert!(error.contains("has refs or worktrees"), "{error}");
        assert_eq!(run(&bare, &["rev-parse", "refs/yard/parked/old"]), old_base);
        run(&bare, &["update-ref", "-d", "refs/yard/parked/old"]);
        let linked = stand.dir.join("linked");
        let linked_path = linked.to_str().unwrap();
        run(
            &bare,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                linked_path,
                &old_base,
            ],
        );
        assert_eq!(run(&bare, &["for-each-ref", "--format=%(refname)"]), "");
        let error = stand.push(&commit, bundle.clone()).unwrap_err().to_string();
        assert!(error.contains("has refs or worktrees"), "{error}");
        assert_eq!(
            run(&bare, &["rev-parse", "--show-object-format=storage"]),
            "sha1"
        );
        assert_eq!(run(&linked, &["rev-parse", "HEAD"]), old_base);
        assert_eq!(stand.remote_branch(), "");
        run(&bare, &["worktree", "remove", linked_path]);
        stand.push(&commit, bundle).unwrap();
        assert_eq!(stand.remote_branch(), commit);
    }

    #[test]
    fn repairs_a_blob_even_when_fetch_succeeds() {
        let stand = Stand::new("silent-empty");
        fs::write(stand.lane.join("content"), "important content\n").unwrap();
        run(&stand.lane, &["add", "content"]);
        run(&stand.lane, &["commit", "-qm", "add content"]);
        run(
            &stand.lane,
            &[
                "push",
                "-q",
                stand.dir.join("remote.git").to_str().unwrap(),
                "HEAD:main",
            ],
        );
        let blob = run(&stand.lane, &["rev-parse", "HEAD:content"]);
        let bare = stand.git.clones.join(REPO);
        let args = [
            "fetch",
            "--quiet",
            "--prune",
            "origin",
            "+refs/heads/*:refs/remotes/origin/*",
        ];
        stand.git.fetch_bare(&bare, &args).unwrap();
        let object = bare.join("objects").join(&blob[..2]).join(&blob[2..]);
        fs::remove_file(&object).unwrap();
        fs::write(&object, []).unwrap();
        assert!(
            stand.git.run(&bare, &args).unwrap().success,
            "fixture must reproduce a silent successful fetch"
        );
        stand.git.fetch_bare(&bare, &args).unwrap();
        assert_eq!(run(&bare, &["cat-file", "-p", &blob]), "important content");
    }

    #[test]
    fn empty_head_is_preserved_and_push_continues() {
        let stand = Stand::new("empty-head");
        let bare = stand.git.clones.join(REPO);
        fs::write(bare.join("HEAD"), []).unwrap();
        let [_, two] = &stand.commits;
        let bundle = stand.bundle(&[("refs/yard/bundle/t-1", two)]);
        stand.push(two, bundle).unwrap();
        assert_eq!(stand.remote_branch(), *two);
        let saved = fs::read_dir(bare.join("yard-repair"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::metadata(saved.join("HEAD")).unwrap().len(), 0);
        assert_eq!(
            fs::read_to_string(bare.join("HEAD")).unwrap(),
            "ref: refs/heads/main\n"
        );
    }

    #[test]
    fn repair_directory_survives_process_id_reuse() {
        let stand = Stand::new("repair-collision");
        let root = stand.dir.join("repairs");
        fs::create_dir(&root).unwrap();
        let first = repair_dir(&root, 123, &AtomicU32::new(0)).unwrap();
        fs::write(first.join("kept"), "do not overwrite").unwrap();
        let second = repair_dir(&root, 123, &AtomicU32::new(0)).unwrap();
        assert_ne!(first, second);
        assert_eq!(
            fs::read_to_string(first.join("kept")).unwrap(),
            "do not overwrite"
        );
    }

    #[test]
    fn worker_repairs_empty_bare_files_before_push() {
        let stand = Stand::new("empty-bare");
        let bare = stand.git.clones.join(REPO);
        stand
            .git
            .fetch_bare(
                &bare,
                &["fetch", "origin", "+refs/heads/*:refs/remotes/origin/*"],
            )
            .unwrap();
        let object = bare
            .join("objects")
            .join(&stand.base[..2])
            .join(&stand.base[2..]);
        fs::remove_file(&object).unwrap();
        fs::write(&object, []).unwrap();
        let reference = bare.join("refs/remotes/origin/main");
        fs::write(&reference, []).unwrap();
        let nonempty = bare.join("refs/heads/keep");
        fs::create_dir_all(nonempty.parent().unwrap()).unwrap();
        fs::write(&nonempty, format!("{}\n", stand.base)).unwrap();
        let [_, two] = &stand.commits;
        let bundle = stand.bundle(&[("refs/yard/bundle/t-1", two)]);
        stand.push(two, bundle).unwrap();
        assert_eq!(stand.remote_branch(), *two);
        assert_eq!(
            fs::read_to_string(&nonempty).unwrap(),
            format!("{}\n", stand.base)
        );
        let repair = bare.join("yard-repair");
        let saved = fs::read_dir(repair)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            fs::metadata(
                saved
                    .join("objects")
                    .join(&stand.base[..2])
                    .join(&stand.base[2..])
            )
            .unwrap()
            .len(),
            0
        );
        assert_eq!(
            fs::metadata(saved.join("refs/remotes/origin/main"))
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn a_bundle_of_the_expected_commit_lands_on_the_tickets_branch() {
        let stand = Stand::new("lands");
        let [_, two] = &stand.commits;
        let bundle = stand.bundle(&[("refs/yard/bundle/t-1", two)]);
        stand.push(two, bundle).unwrap();
        assert_eq!(&stand.remote_branch(), two);
    }

    #[test]
    fn a_bundle_whose_ref_is_another_commit_is_refused() {
        let stand = Stand::new("other-commit");
        let [one, two] = &stand.commits;
        let bundle = stand.bundle(&[("refs/yard/bundle/t-1", one)]);
        let error = stand.push(two, bundle).unwrap_err().to_string();
        assert!(error.contains("must hold only"), "{error}");
        assert_eq!(stand.remote_branch(), "");
    }

    #[test]
    fn a_bundle_with_another_ref_beside_the_expected_one_is_refused() {
        let stand = Stand::new("two-refs");
        let [one, two] = &stand.commits;
        let refs = [
            ("refs/yard/bundle/t-1", two.as_str()),
            ("refs/heads/main", one.as_str()),
        ];
        let bundle = stand.bundle(&refs);
        let error = stand.push(two, bundle).unwrap_err().to_string();
        assert!(error.contains("must hold only"), "{error}");
        assert_eq!(stand.remote_branch(), "");
    }

    #[test]
    fn a_bundle_of_the_commit_under_another_name_is_refused() {
        let stand = Stand::new("other-name");
        let [_, two] = &stand.commits;
        let bundle = stand.bundle(&[("refs/yard/bundle/t-2", two)]);
        let error = stand.push(two, bundle).unwrap_err().to_string();
        assert!(error.contains("must hold only"), "{error}");
        assert_eq!(stand.remote_branch(), "");
    }

    #[test]
    fn a_push_to_an_imported_base_branch_is_refused() {
        let stand = Stand::new("base");
        let [_, two] = &stand.commits;
        let bundled = Bundled {
            commit: CommitSha(two.clone()),
            target: Some("main".to_string()),
            bundle: Some(stand.bundle(&[("refs/yard/bundle/t-1", two)])),
            bytes: None,
        };
        let to = PushTo::Imported("main".to_string());
        let error = stand
            .git
            .push_bundled("example/widgets", TICKET, || Ok(Some((bundled, to))))
            .unwrap_err()
            .to_string();
        assert!(error.contains("refusing to push there"), "{error}");
    }

    #[test]
    fn a_source_that_fails_under_the_lock_pushes_nothing() {
        let stand = Stand::new("fenced");
        let result = stand.git.push_bundled("example/widgets", TICKET, || {
            Err(failed("the connection has dropped".to_string()))
        });
        assert!(result.is_err());
        assert_eq!(stand.remote_branch(), "");
    }

    #[test]
    fn a_bare_repository_a_stopped_start_left_without_an_origin_gets_one() {
        let dir = crate::testing::temp_path("bundle-no-origin");
        let _ = fs::remove_dir_all(&dir);
        let repo = dir.join("example/widgets");
        fs::create_dir_all(&repo).unwrap();
        run(&repo, &["init", "--quiet", "--bare"]);
        let git = LiveGit::new(&dir, &dir);
        git.bare_repo("example/widgets").unwrap();
        assert_eq!(
            run(&repo, &["remote", "get-url", "origin"]),
            "https://github.com/example/widgets.git"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// D-816-1: yardd's clone keeps a bundled head as the parked ref, and
    /// drops it only when it still holds the commit given, or always with
    /// none. A bundle whose base the clone lacks is refused, untouched.
    #[test]
    fn a_received_head_is_kept_as_the_parked_ref_until_dropped() {
        let stand = Stand::new("parked");
        let bare = stand.dir.join("bare/example/widgets");
        let parked = parked_ref("yard/t-1");
        let bundled = Bundled {
            commit: CommitSha(stand.commits[1].clone()),
            target: None,
            bundle: Some(stand.bundle(&[(&bundle_ref(TICKET), &stand.commits[1])])),
            bytes: None,
        };
        let lacking = stand.git.receive_parked(REPO, TICKET, "yard/t-1", &bundled);
        assert!(lacking.is_err(), "{lacking:?}");
        assert!(!stand.git.exists(&bare, &parked).unwrap());

        stand.git.refresh_base(REPO).unwrap();
        let clone = stand
            .git
            .receive_parked(REPO, TICKET, "yard/t-1", &bundled)
            .unwrap();
        assert_eq!(clone, bare);
        assert_eq!(run(&bare, &["rev-parse", &parked]), stand.commits[1]);
        assert!(!stand.git.exists(&bare, &incoming_ref(TICKET)).unwrap());

        let other = CommitSha(stand.commits[0].clone());
        stand
            .git
            .drop_parked(REPO, "yard/t-1", Some(&other))
            .unwrap();
        assert_eq!(run(&bare, &["rev-parse", &parked]), stand.commits[1]);
        stand.git.drop_parked(REPO, "yard/t-1", None).unwrap();
        assert!(!stand.git.exists(&bare, &parked).unwrap());
        stand.git.drop_parked(REPO, "yard/t-1", None).unwrap();
    }
}
