//! Recoverable merge-save baselines and provenance of copies yard writes.

use super::*;

impl LiveGit {
    /// Use the same ref names as `merge_fetched`: they are part of the
    /// conflict-marker bytes, not merely ways to name the two commits.
    pub(super) fn original_merge(
        &self,
        dir: &Path,
        head: &str,
        main: &str,
    ) -> Result<String, PortError> {
        let git_dir = PathBuf::from(self.git(dir, &["rev-parse", "--absolute-git-dir"])?);
        let bare = git_dir.join("yard-original-merge");
        if bare.exists() {
            fs::remove_dir_all(&bare).map_err(|e| failed(e.to_string()))?;
        }
        self.git(dir, &["init", "--bare", "--quiet", &bare.to_string_lossy()])?;
        let objects = PathBuf::from(self.git(
            dir,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "objects",
            ],
        )?);
        let env = [("GIT_OBJECT_DIRECTORY", objects.as_os_str())];
        let made = (|| {
            self.git_env(&bare, &["update-ref", "--no-deref", "HEAD", head], &env)?;
            let remote = format!("refs/remotes/origin/{}", self.main);
            self.git_env(&bare, &["update-ref", &remote, main], &env)?;
            let args = [
                "-c",
                "merge.conflictStyle=merge",
                "merge-tree",
                "--write-tree",
                "-z",
                "HEAD",
                &remote,
            ];
            let output = self.run_env(&bare, &args, &env)?;
            if !matches!(output.code, Some(0 | 1)) {
                return Err(output.failure(&args));
            }
            Ok(output
                .stdout
                .split('\0')
                .next()
                .unwrap_or_default()
                .to_string())
        })();
        let _ = fs::remove_dir_all(&bare);
        made
    }

    /// An absent or unrebuildable baseline keeps the conservative old restore.
    pub(super) fn saved_baseline(
        &self,
        dir: &Path,
        save: &str,
    ) -> Result<Option<String>, PortError> {
        let message = self.git(dir, &["log", "-1", "--format=%B", save])?;
        let Some(main) = message
            .lines()
            .find_map(|line| line.strip_prefix("Yard-Merge-Main: "))
        else {
            return Ok(None);
        };
        Ok(self.original_merge(dir, &format!("{save}^"), main).ok())
    }

    pub(super) fn tree_commit(&self, dir: &Path, tree: &str) -> Result<String, PortError> {
        self.git(dir, &["commit-tree", tree, "-m", "yard merge baseline"])
    }

    fn beside_record(&self, dir: &Path) -> Result<PathBuf, PortError> {
        Ok(self.kept_save(dir)?.with_file_name("yard-beside"))
    }

    pub(super) fn recorded_beside(&self, dir: &Path) -> Result<Vec<(String, String)>, PortError> {
        let path = self.beside_record(dir)?;
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| failed(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(failed(e.to_string())),
        }
    }

    pub(super) fn record_beside(
        &self,
        dir: &Path,
        copies: &[(String, String)],
    ) -> Result<(), PortError> {
        let mut all = self.recorded_beside(dir)?;
        for copy in copies {
            if !all.contains(copy) {
                all.push(copy.clone());
            }
        }
        let bytes = serde_json::to_vec(&all).map_err(|e| failed(e.to_string()))?;
        fs::write(self.beside_record(dir)?, bytes).map_err(|e| failed(e.to_string()))
    }

    pub(super) fn import_beside(&self, dir: &Path, save: &str) -> Result<(), PortError> {
        let message = self.git(dir, &["log", "-1", "--format=%B", save])?;
        let mut copies = Vec::new();
        for line in message.lines() {
            if let Some((blob, path)) = line
                .strip_prefix("Yard-Beside: ")
                .and_then(|s| s.split_once(' '))
            {
                let path =
                    serde_json::from_str::<String>(path).unwrap_or_else(|_| path.to_string());
                copies.push((path, blob.to_string()));
            }
        }
        self.record_beside(dir, &copies)
    }

    /// Do not infer ownership from a suffix. Only an unchanged, untracked,
    /// regular file recorded when yard wrote it can be put aside.
    pub(super) fn set_aside_beside(&self, dir: &Path) -> Result<(), PortError> {
        let copies = self.recorded_beside(dir)?;
        let root = self.kept_save(dir)?.with_file_name("yard-set-aside");
        let mut remaining = Vec::new();
        for (path, blob) in copies {
            let relative = Path::new(&path);
            if relative
                .components()
                .any(|p| !matches!(p, std::path::Component::Normal(_)))
            {
                continue;
            }
            let file = dir.join(relative);
            if !fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let untracked = self.git(
                dir,
                &[
                    "ls-files",
                    "--others",
                    "--exclude-standard",
                    "-z",
                    "--",
                    &path,
                ],
            )?;
            if untracked != format!("{path}\0")
                || self.git(dir, &["hash-object", "--", &path])? != blob
            {
                remaining.push((path, blob));
                continue;
            }
            // Content-addressed directories retain distinct generations without
            // overwriting earlier saved work, with readable original paths.
            let target = root.join(&blob).join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| failed(e.to_string()))?;
            }
            if target.exists() {
                if self.git(dir, &["hash-object", "--", &target.to_string_lossy()])? != blob {
                    return Err(failed("set-aside saved work changed".to_string()));
                }
                fs::remove_file(file).map_err(|e| failed(e.to_string()))?;
            } else {
                fs::rename(file, target).map_err(|e| failed(e.to_string()))?;
            }
        }
        let bytes = serde_json::to_vec(&remaining).map_err(|e| failed(e.to_string()))?;
        fs::write(self.beside_record(dir)?, bytes).map_err(|e| failed(e.to_string()))
    }
}
