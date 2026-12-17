//! The build output a model job left in its lane's worktree (repos.md
//! section 6, `worktree_build_gb`; t-728): measured when the job ends, for a
//! repo whose builds belong in a slot.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{ORDER, Order};

/// The build output under the worktree of the job whose dir is `dir`, in MB
/// rounded up, when its order asks for it: `None` when it does not, for a
/// review job's checkout of its own, and when the worktree is gone.
pub(super) fn measured(dir: &Path) -> Option<u32> {
    let text = fs::read_to_string(dir.join(ORDER)).ok()?;
    let order: Order = serde_json::from_str(&text).ok()?;
    if !order.measure_build || order.review.is_some() || !order.worktree.is_dir() {
        return None;
    }
    let bytes = build_bytes(&order.worktree);
    Some(u32::try_from(bytes.div_ceil(1 << 20)).unwrap_or(u32::MAX))
}

/// The bytes of build output under `dir`: what git ignores there (`target`,
/// `build`, `dist`: whatever the repo's build leaves and its ignore file
/// names) and each directory named `target` holding a `CACHEDIR.TAG`, as
/// `park_clean` finds them, whether ignored or not. Symlinks are not
/// followed and `.git` is not entered. What cannot be read counts nothing.
pub(super) fn build_bytes(dir: &Path) -> u64 {
    let ignored = ignored_paths(dir);
    let mut total = 0u64;
    for path in &ignored {
        total = total.saturating_add(path_bytes(path));
    }
    total.saturating_add(tagged_bytes(dir, &ignored))
}

/// The paths under `dir` git ignores, an ignored directory as one entry.
fn ignored_paths(dir: &Path) -> Vec<PathBuf> {
    let Ok(out) = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    out.stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .filter_map(|path| std::str::from_utf8(path).ok())
        .map(|path| dir.join(path.trim_end_matches('/')))
        .collect()
}

fn path_bytes(path: &Path) -> u64 {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => tree_bytes(path),
        Ok(meta) if meta.is_file() => meta.len(),
        _ => 0,
    }
}

/// The bytes of tagged `target` directories under `dir` that `ignored` does
/// not already hold.
fn tagged_bytes(dir: &Path, ignored: &[PathBuf]) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if !kind.is_dir() || entry.file_name() == ".git" || ignored.contains(&path) {
            continue;
        }
        total = total.saturating_add(
            match entry.file_name() == "target" && path.join("CACHEDIR.TAG").is_file() {
                true => tree_bytes(&path),
                false => tagged_bytes(&path, ignored),
            },
        );
    }
    total
}

/// The bytes of every file under `dir`, symlinks not followed.
pub(super) fn tree_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(meta) = entry.path().symlink_metadata() else {
            continue;
        };
        total = total.saturating_add(match meta.is_dir() {
            true => tree_bytes(&entry.path()),
            false if meta.is_file() => meta.len(),
            false => 0,
        });
    }
    total
}
