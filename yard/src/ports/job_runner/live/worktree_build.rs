//! The build output a model job left in its lane's worktree (repos.md
//! section 6, `worktree_build_gb`; t-728): measured when the job ends, for a
//! repo whose builds belong in a slot.

use std::fs;
use std::path::Path;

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

/// The bytes the build directories under `dir` hold: each directory named
/// `target` holding a `CACHEDIR.TAG`, as `park_clean` finds them. Symlinks
/// are not followed and `.git` is not entered. What cannot be read counts
/// nothing.
pub(super) fn build_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() || entry.file_name() == ".git" {
            continue;
        }
        let path = entry.path();
        total = total.saturating_add(
            match entry.file_name() == "target" && path.join("CACHEDIR.TAG").is_file() {
                true => tree_bytes(&path),
                false => build_bytes(&path),
            },
        );
    }
    total
}

/// The bytes of every file under `dir`, symlinks not followed.
fn tree_bytes(dir: &Path) -> u64 {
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
