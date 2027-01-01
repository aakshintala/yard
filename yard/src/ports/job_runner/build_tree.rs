//! A shared cargo build directory's record of the tree last built in it, and
//! the directory it was built in
//! (repos.md section 3, "A shared build directory knows its last tree",
//! D-1171-1). Edited for how a build in a slot's directory is kept from
//! linking a workspace crate another tree built.
//!
//! Cargo gives a workspace's own crates the same unit hash from any worktree
//! and judges them fresh by their sources' mtimes against the artifacts', so
//! a source older than an artifact another tree built is taken as built. A
//! build into a shared `CARGO_TARGET_DIR` therefore runs [`prepare`] first:
//! it reads the tree id and build directory recorded there, and when either
//! is not that of the build about to run, runs `cargo clean -p` for every
//! workspace member (third party crates stay built), in that directory and in
//! every cargo target directory nested under it, which a build may make for a
//! cargo it runs itself (t-1259). The path counts because a crate may compile
//! it in (`env!("CARGO_MANIFEST_DIR")`), which cargo does not see change
//! (t-1526). The record is removed for the build and written
//! again by [`ended`] only after a command that ended by itself: one that
//! passed, or one that failed and left the tree as it was (t-3506). A build
//! that was killed half way leaves no record, and the next build cleans.
//! Each cargo run here is made in its manifest's directory, so rustup picks
//! the toolchain the workspace's build uses (t-1381). A clean is run a second
//! time under the `RUSTUP_TOOLCHAIN` this process inherited, which the build
//! may run under. When either fails (a workspace whose dependencies cannot be
//! resolved offline, t-1457), the members' build records are removed here
//! ([`remove_units`]); only when that fails is the directory removed.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

/// The file in the target directory naming the tree its workspace crates
/// were last built from, by a command that ended by itself, and on a second line the
/// directory they were built in.
pub(crate) const RECORD: &str = ".yard-tree";
/// The record of the build running now, renamed to [`RECORD`] once
/// [`ended`] keeps it.
const PENDING: &str = ".yard-tree.pending";
/// The scratch index the tree id is computed with.
const INDEX: &str = ".yard-tree.index";

/// What [`prepare`] did before a build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Prepared {
    /// The directory last built this tree at this path: nothing cleaned.
    Same,
    /// The directory was empty or new: nothing to clean.
    Fresh,
    /// It last built another tree or at another path, or recorded none:
    /// these workspace crates were cleaned.
    Cleaned(Vec<String>),
    /// The crates could not be cleaned, so the whole directory was removed: this build is
    /// cold. The reason.
    Removed(String),
    /// `tree_dir` is not a git worktree: no tree to compare, nothing done.
    NoTree,
}

impl Prepared {
    /// The line a build's log shows for it, if any.
    pub(crate) fn note(&self) -> Option<String> {
        match self {
            Prepared::Same | Prepared::Fresh | Prepared::NoTree => None,
            Prepared::Cleaned(crates) => Some(format!(
                "yard: the build directory last built another tree or path: cleaned {} workspace crate(s) ({})",
                crates.len(),
                crates.join(", ")
            )),
            Prepared::Removed(why) => Some(format!(
                "yard: the build directory last built another tree or path and its clean failed ({why}): removed it, this build is cold"
            )),
        }
    }
}

/// The cargo target directory a build's environment names, when absolute:
/// the last `CARGO_TARGET_DIR` entry of `env`.
pub(crate) fn target_of(env: &[(String, String)]) -> Option<PathBuf> {
    env.iter()
        .rev()
        .find(|(name, _)| name == "CARGO_TARGET_DIR")
        .map(|(_, value)| PathBuf::from(value))
        .filter(|path| path.is_absolute())
}

/// `NAME=value` entries as pairs; an entry with no `=` is left out.
pub(crate) fn pairs(entries: &[String]) -> Vec<(String, String)> {
    entries
        .iter()
        .filter_map(|entry| entry.split_once('='))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

/// Before a build into `target`: the tree of the git worktree `tree_dir` (its
/// files as they are, untracked ones included, ignored ones not) and
/// `build_dir`, resolved, against what `target` records. When either differs,
/// or `target` records none (one naming no path included), every
/// workspace member found under `build_dir` (where the build runs: the
/// worktree itself, or a copy of it) is cleaned with `cargo clean -p`, run
/// with `env` added. Crates that can be neither cleaned nor have their build
/// records removed, or a workspace that cannot be read, remove `target` whole.
/// The record is
/// removed, and this build's is kept as pending for [`ended`].
pub(crate) fn prepare(
    tree_dir: &Path,
    build_dir: &Path,
    target: &Path,
    env: &[(String, String)],
) -> io::Result<Prepared> {
    let existed = target.is_dir();
    fs::create_dir_all(target)?;
    let tree = match tree_id(tree_dir, &target.join(INDEX)) {
        Ok(Some(tree)) => tree,
        Ok(None) => {
            let _ = fs::remove_file(target.join(PENDING));
            return Ok(Prepared::NoTree);
        }
        // A git worktree whose tree cannot be read: what the directory holds
        // cannot be told from this tree, so the build starts cold.
        Err(why) => {
            fs::remove_dir_all(target)?;
            fs::create_dir_all(target)?;
            return Ok(Prepared::Removed(why));
        }
    };
    let built_at = build_dir.canonicalize()?;
    let record = format!("{tree}\n{}\n", built_at.display());
    let recorded = fs::read_to_string(target.join(RECORD)).ok();
    remove_if_there(&target.join(RECORD))?;
    remove_if_there(&target.join(PENDING))?;
    let prepared = if recorded.as_deref() == Some(record.as_str()) {
        Prepared::Same
    } else if !existed || only_records(target)? {
        Prepared::Fresh
    } else {
        match clean(build_dir, target, env) {
            Ok(crates) => Prepared::Cleaned(crates),
            Err(why) => {
                fs::remove_dir_all(target)?;
                fs::create_dir_all(target)?;
                Prepared::Removed(why)
            }
        }
    };
    fs::write(target.join(PENDING), record)?;
    Ok(prepared)
}

/// After a command built into `target` and ended by itself with `code`:
/// what [`prepare`] kept, its tree the one taken before the command and
/// compared against, becomes the directory's record, or nothing does.
///
/// A pass keeps it without taking the tree again: a check may edit its own
/// sources, and the next check at the same head must still find the directory
/// built for it. A failure keeps it only when the tree of `tree_dir` is still
/// that one. A code in [`SIGNALLED`] keeps none. Nothing when no build was
/// prepared.
pub(crate) fn ended(tree_dir: &Path, target: &Path, code: i32) -> io::Result<()> {
    match code {
        0 => built(target),
        code if SIGNALLED.contains(&code) => Ok(()),
        _ => {
            let Some(pending) = fs::read_to_string(target.join(PENDING)).ok() else {
                return Ok(());
            };
            match tree_id(tree_dir, &target.join(INDEX)) {
                Ok(Some(tree)) if pending.lines().next() == Some(tree.as_str()) => built(target),
                _ => Ok(()),
            }
        }
    }
}

/// The codes a shell reports for a child a signal killed: 128 plus the
/// signal's number, 1 to 64. A command that exits with one by itself cannot be
/// told apart, so it is read as killed.
const SIGNALLED: std::ops::RangeInclusive<i32> = 129..=192;

/// Make the pending record the directory's.
fn built(target: &Path) -> io::Result<()> {
    match fs::rename(target.join(PENDING), target.join(RECORD)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// Whether `target` holds nothing but this module's own files.
fn only_records(target: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(target)? {
        let name = entry?.file_name();
        if ![RECORD, PENDING, INDEX].iter().any(|own| name == *own) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The tree id of the worktree `dir` as its files are: its index copied to
/// `scratch`, every change added to that copy, and the copy written as a
/// tree. The worktree's own index is not touched. `None` when `dir` is not
/// a git worktree (`Ok(None)`); any other failure is an `Err`.
fn tree_id(dir: &Path, scratch: &Path) -> Result<Option<String>, String> {
    let git = |args: &[&str]| -> Result<String, String> {
        let output = Command::new("git")
            .args(["-c", "core.fsync=committed", "-c", "core.fsyncMethod=batch"])
            .args(args)
            .current_dir(dir)
            .env("GIT_INDEX_FILE", scratch)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|error| format!("running git {}: {error}", args[0]))?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        } else {
            Err(format!(
                "git {} exited {}",
                args[0],
                output.status.code().unwrap_or(-1)
            ))
        }
    };
    let index = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-path", "index"])
        .current_dir(dir)
        .env_remove("GIT_INDEX_FILE")
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("running git rev-parse: {error}"))?;
    if !index.status.success() {
        return Ok(None);
    }
    let index = PathBuf::from(String::from_utf8_lossy(&index.stdout).trim());
    let _ = fs::remove_file(scratch);
    // A worktree with no index yet starts from an empty one; the copy keeps
    // its file stats, so only changed files are read.
    if index.is_file() {
        fs::copy(&index, scratch).map_err(|error| format!("copying the index: {error}"))?;
    }
    let tree = git(&["add", "-A", "--", "."]).and_then(|_| git(&["write-tree"]));
    let _ = fs::remove_file(scratch);
    match tree? {
        tree if tree.is_empty() => Err("git write-tree printed nothing".to_string()),
        tree => Ok(Some(tree)),
    }
}

/// Run `cargo clean -p` into `target`, and into every cargo target directory
/// nested under it ([`nested_targets`]), for every workspace member under
/// `build_dir`, one call per workspace and directory; the members cleaned, or
/// why it failed.
fn clean(build_dir: &Path, target: &Path, env: &[(String, String)]) -> Result<Vec<String>, String> {
    let mut targets = vec![target.to_path_buf()];
    targets.extend(nested_targets(target));
    let mut cleaned = Vec::new();
    for (root, members) in workspaces(build_dir, env)? {
        for target in &targets {
            clean_one(&root, &members, target, env)?;
        }
        cleaned.extend(members);
    }
    Ok(cleaned)
}

/// How deep under a target directory [`nested_targets`] looks.
const NESTED_DEPTH: usize = 3;

/// The cargo target directories under `target` (t-1259): a build may run
/// cargo again into a directory of its own under the one its environment
/// names (the app's live tests build yard into `<target>/yard-live`), and
/// that directory's workspace crates are judged fresh by mtime like the
/// outer one's. One is a directory holding cargo's `CACHEDIR.TAG` or a
/// profile directory ([`is_profile`]): cargo writes the tag only into a
/// directory it makes itself, so one made before cargo ran there has none
/// (t-2115). Found up to [`NESTED_DEPTH`] levels down; a profile directory is
/// not looked into, nor a symlink followed.
fn nested_targets(target: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut level = vec![target.to_path_buf()];
    for _ in 0..NESTED_DEPTH {
        let mut next = Vec::new();
        for dir in level {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                let path = entry.path();
                if is_profile(&path) {
                    continue;
                }
                if path.join("CACHEDIR.TAG").is_file()
                    || dirs_in(&path).is_ok_and(|dirs| dirs.iter().any(|dir| is_profile(dir)))
                {
                    found.push(path.clone());
                }
                next.push(path);
            }
        }
        level = next;
    }
    found.sort();
    found
}

/// Whether `dir` is a profile directory, which cargo builds into: it holds
/// cargo's `.cargo-lock`, or `.fingerprint`, which cargo 1.100's layout no
/// longer has.
fn is_profile(dir: &Path) -> bool {
    dir.join(".cargo-lock").is_file() || dir.join(".fingerprint").is_dir()
}

/// `cargo clean -p` of `members` of the workspace at `root` into `target`.
fn clean_one(
    root: &Path,
    members: &[String],
    target: &Path,
    env: &[(String, String)],
) -> Result<(), String> {
    let clean = || {
        let mut cargo = cargo(root, env);
        cargo
            .env("CARGO_TARGET_DIR", target)
            .arg("clean")
            .arg("--offline")
            .arg("--manifest-path")
            .arg(root.join("Cargo.toml"));
        for member in members {
            cargo.arg("-p").arg(member);
        }
        cargo
    };
    // The build may run under the toolchain this process was given, and one
    // cargo version's clean can leave another's artifacts behind while
    // exiting 0, so that toolchain cleans too.
    let mut inherited_failed = false;
    if !env.iter().any(|(name, _)| name == "RUSTUP_TOOLCHAIN")
        && let Some(inherited) = std::env::var_os("RUSTUP_TOOLCHAIN")
    {
        let output = clean().env("RUSTUP_TOOLCHAIN", inherited).output();
        inherited_failed = !output.is_ok_and(|output| output.status.success());
    }
    let output = clean()
        .output()
        .map_err(|error| format!("running cargo clean: {error}"))?;
    // A clean has to resolve the workspace's dependencies, which the host's
    // offline cache may not hold, and an inherited toolchain may be too old to
    // read them. Either may still have built an earlier tree here, so what it
    // would have cleaned is removed without cargo.
    if inherited_failed || !output.status.success() {
        remove_units(target, members).map_err(|error| {
            let mut why = format!("removing the crates' build records: {error}");
            if !output.status.success() {
                why += &format!(
                    ", after cargo clean in {} exited {}: {}",
                    root.display(),
                    output.status.code().unwrap_or(-1),
                    error_line(&output.stderr)
                );
            }
            why
        })?;
    }
    Ok(())
}

/// Remove cargo's record of every build of `members` (`name@version`) in the
/// target directory `target`, whichever cargo version made it: without its
/// fingerprint a crate is built again. A profile directory (`<target>/debug`
/// or `<target>/<triple>/debug`) holds them as `.fingerprint/<name>-<hash>`
/// up to cargo 1.99 and as `build/<name>` in 1.100. A directory that cannot
/// be read or removed is an error.
fn remove_units(target: &Path, members: &[String]) -> io::Result<()> {
    let names: Vec<&str> = members
        .iter()
        .map(|member| member.split('@').next().unwrap_or(member))
        .collect();
    let is_members = |entry: &str| {
        names.iter().any(|name| match entry.strip_prefix(name) {
            Some("") => true,
            Some(rest) => rest.strip_prefix('-').is_some_and(|hash| {
                hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            }),
            None => false,
        })
    };
    let mut profiles = Vec::new();
    for dir in dirs_in(target)? {
        profiles.extend(dirs_in(&dir)?);
        profiles.push(dir);
    }
    for profile in profiles {
        for units in [".fingerprint", "build"] {
            for unit in dirs_in(&profile.join(units))? {
                if unit
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_members)
                {
                    fs::remove_dir_all(&unit)?;
                }
            }
        }
    }
    Ok(())
}

/// The directories in `dir`, symlinks left out; none when `dir` is not there.
fn dirs_in(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            found.push(entry.path());
        }
    }
    Ok(found)
}

/// cargo run in `dir`, the directory of the manifest it is about, with `env`
/// added. rustup picks the toolchain from where cargo runs, not from
/// `--manifest-path`, so the inherited `RUSTUP_TOOLCHAIN`, which would
/// override the directory's pin, is dropped; one `env` sets is the build's
/// own and is kept. Uncoloured, for [`error_line`] to read what it says.
fn cargo(dir: &Path, env: &[(String, String)]) -> Command {
    let mut cargo = Command::new("cargo");
    cargo.current_dir(dir).env_remove("RUSTUP_TOOLCHAIN");
    for (name, value) in env {
        cargo.env(name, value);
    }
    cargo
        .env("CARGO_TERM_COLOR", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    cargo
}

/// What a failed cargo said went wrong: its first `error` line, not the hint
/// it ends on, or its last line when it printed none.
fn error_line(stderr: &[u8]) -> String {
    let said = String::from_utf8_lossy(stderr);
    let mut lines = said.lines().map(str::trim);
    lines
        .clone()
        .find(|line| line.starts_with("error"))
        .or_else(|| lines.rfind(|line| !line.is_empty()))
        .unwrap_or("")
        .to_string()
}

/// What cargo's `error:` line says of a package under a workspace's directory
/// that is neither a member of it nor excluded from it (t-1438).
const STRAY: &str = "current package believes it's in a workspace when it's not";

/// Each cargo workspace among the `Cargo.toml` files git sees under
/// `build_dir`, tracked or new but not ignored: its root and its members as
/// `name@version`. A manifest cargo cannot read is an error, except one it
/// refuses as under a workspace that does not have it ([`STRAY`]).
fn workspaces(
    build_dir: &Path,
    env: &[(String, String)],
) -> Result<Vec<(PathBuf, Vec<String>)>, String> {
    let listed = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .args(["--", ":(glob)**/Cargo.toml"])
        .current_dir(build_dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("running git ls-files: {error}"))?;
    if !listed.status.success() {
        return Err("git ls-files failed in the build directory".to_string());
    }
    let mut manifests: Vec<PathBuf> = String::from_utf8_lossy(&listed.stdout)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(|path| build_dir.join(path))
        .collect();
    // Shallow ones first: a workspace's root names its members, which then
    // need no call of their own.
    manifests.sort_by_key(|path| path.components().count());
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for manifest in manifests {
        let manifest = manifest.canonicalize().unwrap_or(manifest);
        if seen.contains(&manifest) {
            continue;
        }
        let dir = manifest.parent().unwrap_or(build_dir);
        let output = cargo(dir, env)
            .stdout(Stdio::piped())
            .args([
                "metadata",
                "--offline",
                "--no-deps",
                "--format-version",
                "1",
            ])
            .arg("--manifest-path")
            .arg(&manifest)
            .output()
            .map_err(|error| format!("running cargo metadata: {error}"))?;
        if !output.status.success() {
            // Cargo cannot build a stray package either, so the directory
            // holds none of its crates.
            if error_line(&output.stderr).contains(STRAY) {
                continue;
            }
            // Any other manifest that cannot be read leaves its crates
            // unknown, so none can be cleaned: fail, and the caller starts
            // the build cold.
            return Err(format!(
                "cargo metadata of {} exited {}: {}",
                manifest.display(),
                output.status.code().unwrap_or(-1),
                error_line(&output.stderr)
            ));
        }
        let metadata = serde_json::from_slice::<Value>(&output.stdout)
            .map_err(|error| format!("cargo metadata of {}: {error}", manifest.display()))?;
        let Some(root) = metadata["workspace_root"].as_str().map(PathBuf::from) else {
            return Err(format!(
                "cargo metadata of {} named no workspace root",
                manifest.display()
            ));
        };
        let mut members = Vec::new();
        for package in metadata["packages"].as_array().into_iter().flatten() {
            if let Some(path) = package["manifest_path"].as_str() {
                let path = PathBuf::from(path);
                seen.insert(path.canonicalize().unwrap_or(path));
            }
            if let (Some(name), Some(version)) =
                (package["name"].as_str(), package["version"].as_str())
            {
                members.push(format!("{name}@{version}"));
            }
        }
        let root_manifest = root.join("Cargo.toml");
        seen.insert(root_manifest.canonicalize().unwrap_or(root_manifest));
        if !members.is_empty() && !found.iter().any(|(known, _)| known == &root) {
            found.push((root, members));
        }
    }
    Ok(found)
}

#[cfg(test)]
pub(crate) mod tests;
