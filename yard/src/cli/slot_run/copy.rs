//! `job_build_dir = "slot_copy"` (repos.md section 3, the slot_copy rules):
//! a `yard slot run` command runs in `{slot_dir}/src`, the slot's own copy of
//! the job's files, at a path that never moves, so a build tool that ties its
//! cache to the source path stays warm across tickets.
//!
//! Before the command the copy is made equal to the job's worktree: the files
//! git sees there (tracked, and untracked but not ignored) copied where they
//! differ, and files of the copy git sees that the worktree no longer has
//! removed. Ignored files of the copy (an in-tree build directory) are kept.
//! `{slot_dir}/src/.git` is a file naming the worktree's git directory, so git
//! commands that only read work in the copy. Afterwards, what the command
//! changed in the copy is copied back to the worktree, unless the job is a
//! reviewer's.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The environment entry every command in the copy runs with: git in the
/// copy reads the worktree's index and must never rewrite it.
pub(crate) const NO_GIT_LOCKS: &str = "GIT_OPTIONAL_LOCKS=0";

/// A slot's copy, made ready for one command.
#[derive(Debug)]
pub(crate) struct SlotCopy {
    worktree: PathBuf,
    copy: PathBuf,
    /// Each file of the copy git sees, as it was when the command started.
    before: HashMap<PathBuf, Stamp>,
    copy_back: bool,
}

/// What tells a file changed: a rewrite changes its time or its inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    mtime: i64,
    mtime_ns: i64,
    ino: u64,
    mode: u32,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::symlink_metadata(path).ok()?;
    (!meta.is_dir()).then(|| Stamp {
        len: meta.len(),
        mtime: meta.mtime(),
        mtime_ns: meta.mtime_nsec(),
        ino: meta.ino(),
        mode: meta.mode(),
    })
}

impl SlotCopy {
    /// Make `{slot_dir}/src` equal to the git worktree whose top is
    /// `worktree` and point its `.git` at the worktree's git directory.
    /// `copy_back`: whether [`SlotCopy::copy_back`] writes the worktree.
    pub(crate) fn prepare(
        worktree: &Path,
        slot_dir: &Path,
        copy_back: bool,
    ) -> io::Result<SlotCopy> {
        let copy = slot_dir.join("src");
        fs::create_dir_all(&copy)?;
        let git_dir = git(worktree, &["rev-parse", "--absolute-git-dir"])?;
        let git_dir = String::from_utf8_lossy(&git_dir).trim().to_string();
        let dot_git = copy.join(".git");
        // What the copy held for the ticket before: listed through the old
        // pointer, which the switch below would hide (a file the old ticket
        // tracked and this one ignores).
        let mut held = if dot_git.exists() {
            seen(&copy).unwrap_or_default()
        } else {
            BTreeSet::new()
        };
        let pointer = format!("gitdir: {git_dir}\n");
        if fs::read_to_string(&dot_git).ok().as_deref() != Some(pointer.as_str()) {
            remove(&dot_git)?;
            fs::write(&dot_git, pointer)?;
        }
        let wanted = seen(worktree)?;
        // Removals first, so a file that became a directory, or the reverse,
        // finds its place free.
        if dot_git.exists() {
            held.extend(seen(&copy)?);
        }
        for path in held {
            if !wanted.contains(&path) {
                remove_file(&copy, &path)?;
            }
        }
        for path in &wanted {
            place(&worktree.join(path), &copy, path)?;
        }
        let before = wanted
            .into_iter()
            .filter_map(|path| Some((path.clone(), stamp(&copy.join(&path))?)))
            .collect();
        Ok(SlotCopy {
            worktree: worktree.to_path_buf(),
            copy,
            before,
            copy_back,
        })
    }

    /// Where a caller in `cwd` runs the command: the same place below the
    /// copy; the copy's top when `cwd` is not below the worktree.
    pub(crate) fn dir_for(&self, cwd: &Path) -> PathBuf {
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let top = self
            .worktree
            .canonicalize()
            .unwrap_or_else(|_| self.worktree.clone());
        match cwd.strip_prefix(&top) {
            Ok(below) => self.copy.join(below),
            Err(_) => self.copy.clone(),
        }
    }

    /// Copy what the command changed in the copy back to the worktree, and
    /// remove there what it removed. A reviewer's copy writes nothing.
    pub(crate) fn copy_back(&self) -> io::Result<()> {
        self.copy_back_with(|| {})
    }

    /// [`SlotCopy::copy_back`]; `between` runs after each file's stamp is read.
    fn copy_back_with(&self, between: impl Fn()) -> io::Result<()> {
        if !self.copy_back {
            return Ok(());
        }
        // A copy that is not there was moved (its slot was expired): its
        // missing files are not removals the command made.
        if !self.copy.is_dir() {
            return Err(io::Error::other(format!(
                "the slot's copy {} is gone",
                self.copy.display()
            )));
        }
        // Removals first, so a file that became a directory, or the reverse,
        // finds its place free and what is placed is not removed after.
        for path in self.before.keys() {
            let missing = stamp(&self.copy.join(path)).is_none();
            between();
            if missing {
                // Expiry may have set the copy aside while this loop ran:
                // its files are then missing, and the removals are not the
                // command's. Checked after the stamp, so a copy still there
                // now was there when the file was found missing.
                self.still_here()?;
                remove_file(&self.worktree, path)?;
            }
        }
        for path in seen(&self.copy)? {
            if self.before.get(&path) != stamp(&self.copy.join(&path)).as_ref() {
                place(&self.copy.join(&path), &self.worktree, &path)?;
            }
        }
        // Cut short after the last check: the job fails.
        self.still_here()
    }

    fn still_here(&self) -> io::Result<()> {
        match self.copy.is_dir() {
            true => Ok(()),
            false => Err(io::Error::other(format!(
                "the slot's copy {} was set aside while copying back",
                self.copy.display()
            ))),
        }
    }
}

/// The slot's copy as the guard holds it: made in the environment step, run
/// in, and copied back when the slot is freed.
#[derive(Default)]
pub(crate) struct Hold {
    copy: RefCell<Option<SlotCopy>>,
    failed: Cell<bool>,
}

impl Hold {
    pub(crate) fn set(&self, copy: Option<SlotCopy>) {
        self.copy.replace(copy);
    }

    /// Where the command runs for a caller in `cwd`; `None` with no copy.
    pub(crate) fn dir(&self, cwd: &Path) -> Option<PathBuf> {
        self.copy.borrow().as_ref().map(|copy| copy.dir_for(cwd))
    }

    /// Whether the slot's copy is written back to the worktree when the slot
    /// is freed.
    pub(crate) fn copies_back(&self) -> bool {
        self.copy
            .borrow()
            .as_ref()
            .is_some_and(|copy| copy.copy_back)
    }

    /// Copy back, once, before the slot is freed; a failure is told and kept.
    /// `enter` is asked first, and what it returns is held until the copy is
    /// done: it says whether the slot is still this build's, and keeps
    /// the slot's next build and its expiry out meanwhile. An `Err` is a slot
    /// that is not: nothing is copied, and the failure is kept.
    pub(crate) fn copy_back<H>(&self, enter: impl FnOnce() -> Result<H, String>) {
        let Some(copy) = self.copy.take() else {
            return;
        };
        if !copy.copy_back {
            return;
        }
        let held = enter();
        let done = match &held {
            Ok(_) => copy.copy_back().map_err(|error| error.to_string()),
            Err(why) => Err(why.clone()),
        };
        if let Err(error) = done {
            eprintln!("yard slot-guard: copying the slot's copy back: {error}");
            self.failed.set(true);
        }
    }

    /// The command's exit code, or 1 when its changes were not all copied
    /// back: the caller must not take a formatter's success as saved.
    pub(crate) fn code(&self, code: i32) -> i32 {
        if self.failed.get() && code == 0 {
            1
        } else {
            code
        }
    }
}

/// Run git in `dir` with optional locks off; its stdout.
fn git(dir: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stderr(Stdio::piped())
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "git {} in the slot's copy: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(out.stdout)
}

/// The files git sees under `dir` that are there: tracked, and untracked but
/// not ignored; relative to `dir`. Directories (a submodule) are left out.
fn seen(dir: &Path) -> io::Result<BTreeSet<PathBuf>> {
    let listed = git(
        dir,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    Ok(listed
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| PathBuf::from(OsStr::from_bytes(name)))
        .filter(|path| stamp(&dir.join(path)).is_some())
        .collect())
}

/// Whether the files (or symlinks) `a` and `b` hold the same.
fn same(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else {
        return false;
    };
    match (ma.file_type().is_symlink(), mb.file_type().is_symlink()) {
        (true, true) => fs::read_link(a).ok() == fs::read_link(b).ok(),
        (false, false) if mb.is_file() => {
            ma.len() == mb.len()
                && ma.mode() == mb.mode()
                && fs::read(a)
                    .ok()
                    .is_some_and(|bytes| fs::read(b).ok() == Some(bytes))
        }
        _ => false,
    }
}

/// Copy `from` to `root/path` unless that already holds the same, keeping a
/// symlink a symlink. A file left as it was keeps its time, so a build tool
/// does not see it changed.
fn place(from: &Path, root: &Path, path: &Path) -> io::Result<()> {
    let to = root.join(path);
    if same(from, &to) {
        return Ok(());
    }
    clear_parents(root, path)?;
    remove(&to)?;
    if fs::symlink_metadata(from)?.file_type().is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, &to)
    } else {
        fs::copy(from, &to).map(|_| ())
    }
}

/// Make the directories above `root/path`, removing a file in the way.
fn clear_parents(root: &Path, path: &Path) -> io::Result<()> {
    let mut at = root.to_path_buf();
    let parents: Vec<_> = path
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .collect();
    for part in parents {
        at.push(part);
        if fs::symlink_metadata(&at).is_ok_and(|meta| !meta.is_dir()) {
            fs::remove_file(&at)?;
        }
    }
    match path.parent() {
        Some(parent) => fs::create_dir_all(root.join(parent)),
        None => Ok(()),
    }
}

/// Remove whatever is at `path`, if anything.
fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Remove the file `root/path` and the directories above it it leaves empty.
fn remove_file(root: &Path, path: &Path) -> io::Result<()> {
    remove(&root.join(path))?;
    for parent in path.ancestors().skip(1) {
        if parent.as_os_str().is_empty() || fs::remove_dir(root.join(parent)).is_err() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
