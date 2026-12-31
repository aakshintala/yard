//! The skills pack's clone (`docs/design/skills.md`): a bare repository that
//! is fetched and read, never checked out, so a link in its tree is only an
//! entry with a link's mode.
//!
//! Holds: the fetch of the default branch, the list of a commit's files and
//! the bytes of one. What a skill is belongs to `src/skills.rs`.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use super::{LiveGit, failed, path_text, read_all, read_bytes};
use crate::ports::PortError;

/// The ref that holds the last default branch fetched.
const PACK_REF: &str = "refs/yard/pack";

/// One entry of a commit's tree that is not a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeEntry {
    /// As git writes it: `100644`, `100755`, `120000` for a link, `160000`
    /// for another repository's commit.
    pub(crate) mode: String,
    pub(crate) blob: String,
    /// `None` for another repository's commit.
    pub(crate) size: Option<u64>,
    pub(crate) path: String,
}

impl LiveGit {
    /// Fetch the default branch of `url` into the bare repository `bare`,
    /// made when absent. Returns its commit, which a ref of its own keeps:
    /// a pin still reads it after the branch is rewritten.
    pub(crate) fn fetch_pack(&self, bare: &Path, url: &str) -> Result<String, PortError> {
        if !bare.join("HEAD").is_file() {
            std::fs::create_dir_all(bare)
                .map_err(|error| failed(format!("{}: {error}", bare.display())))?;
            self.git(bare, &["init", "--quiet", "--bare", "."])?;
        }
        let refspec = format!("+HEAD:{PACK_REF}");
        self.git(
            bare,
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                url,
                &refspec,
            ],
        )?;
        let commit = self.git(
            bare,
            &["rev-parse", "--verify", &format!("{PACK_REF}^{{commit}}")],
        )?;
        let kept = format!("refs/yard/versions/{commit}");
        self.git(bare, &["update-ref", &kept, &commit])?;
        Ok(commit)
    }

    /// Every entry of `commit` in `bare`, at every depth.
    pub(crate) fn pack_tree(&self, bare: &Path, commit: &str) -> Result<Vec<TreeEntry>, PortError> {
        let listed = self.git(bare, &["ls-tree", "-r", "-l", "-z", "--full-tree", commit])?;
        listed
            .split('\0')
            .filter(|line| !line.is_empty())
            .map(|line| {
                let entry = || {
                    let (about, path) = line.split_once('\t')?;
                    let mut words = about.split_whitespace();
                    let (mode, _, blob) = (words.next()?, words.next()?, words.next()?);
                    Some(TreeEntry {
                        mode: mode.to_string(),
                        blob: blob.to_string(),
                        size: words.next()?.parse().ok(),
                        path: path.to_string(),
                    })
                };
                entry().ok_or_else(|| failed(format!("git ls-tree gave {line:?}")))
            })
            .collect()
    }

    /// The bytes of `blob` in `bare`.
    pub(crate) fn pack_blob(&self, bare: &Path, blob: &str) -> Result<Vec<u8>, PortError> {
        let mut command = Command::new("git");
        command
            .args(["-C", path_text(bare)?, "cat-file", "blob"])
            .arg(OsStr::new(blob));
        let (status, stdout, stderr) = self.run_captured(command, "git cat-file blob", &[])?;
        if !status.success() {
            return Err(failed(format!(
                "git cat-file blob failed: {}",
                read_all(stderr).trim()
            )));
        }
        Ok(read_bytes(stdout))
    }
}
