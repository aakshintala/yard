//! Durable, path-scoped recovery for the live adapter's migration renumber.

use super::*;

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct RenumberJournal {
    pub head: CommitSha,
    pub rewrites: Vec<(String, String)>,
    pub moves: Vec<(String, String)>,
    pub renumbers: Vec<Renumber>,
    pub files: Vec<RenumberFile>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct RenumberFile {
    pub path: String,
    pub original: Option<String>,
    pub planned: Option<String>,
}

impl LiveGit {
    pub(super) fn renumber_record(&self, path: &Path) -> Result<PathBuf, PortError> {
        Ok(
            PathBuf::from(self.git(path, &["rev-parse", "--absolute-git-dir"])?)
                .join("yard-renumber.json"),
        )
    }

    pub(super) fn renumber_blob(
        &self,
        path: &Path,
        spec: &str,
    ) -> Result<Option<String>, PortError> {
        let result = self.run(path, &["rev-parse", "--verify", spec])?;
        Ok(result.success.then(|| result.stdout.trim().to_string()))
    }

    pub(super) fn renumber_hash(&self, path: &Path, text: &[u8]) -> Result<String, PortError> {
        let temp = self.renumber_record(path)?.with_extension("blob");
        fs::write(&temp, text).map_err(|e| failed(e.to_string()))?;
        let result = self.git(
            path,
            &[
                "hash-object",
                "-w",
                "--no-filters",
                "--",
                &temp.to_string_lossy(),
            ],
        );
        let _ = fs::remove_file(temp);
        result
    }

    pub(super) fn restore_renumber(
        &self,
        path: &Path,
        record: &RenumberJournal,
    ) -> Result<(), PortError> {
        // Validate every path before touching any: both the index and the
        // worktree can hold somebody else's edits after a restart.
        for file in &record.files {
            let disk = match fs::symlink_metadata(path.join(&file.path)) {
                Ok(meta) if meta.is_file() => {
                    Some(self.git(path, &["hash-object", "--no-filters", "--", &file.path])?)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                _ => {
                    return Err(failed(format!(
                        "renumber recovery: unexpected edits in {}",
                        file.path
                    )));
                }
            };
            let staged = self.git(path, &["ls-files", "--stage", "-z", "--", &file.path])?;
            if staged
                .split('\0')
                .filter(|entry| !entry.is_empty())
                .any(|entry| {
                    entry
                        .split_once('\t')
                        .is_none_or(|(meta, _)| !meta.ends_with(" 0"))
                })
            {
                return Err(failed(format!(
                    "renumber recovery: unexpected edits in {}",
                    file.path
                )));
            }
            let index = self.renumber_blob(path, &format!(":{}", file.path))?;
            for blob in [disk, index].into_iter().flatten() {
                if Some(&blob) != file.original.as_ref() && Some(&blob) != file.planned.as_ref() {
                    return Err(failed(format!(
                        "renumber recovery: unexpected edits in {}",
                        file.path
                    )));
                }
            }
        }
        for file in &record.files {
            if file.original.is_some() {
                self.git(
                    path,
                    &[
                        "restore",
                        &format!("--source={}", record.head.0),
                        "--staged",
                        "--worktree",
                        "--",
                        &file.path,
                    ],
                )?;
            } else {
                self.git(
                    path,
                    &["rm", "-f", "--cached", "--ignore-unmatch", "--", &file.path],
                )?;
                match fs::remove_file(path.join(&file.path)) {
                    Ok(()) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(failed(e.to_string())),
                }
            }
        }
        Ok(())
    }

    pub(super) fn apply_renumber(
        &self,
        path: &Path,
        merge: &CommitSha,
        record: RenumberJournal,
    ) -> Result<Option<Renumbered>, PortError> {
        let journal = self.renumber_record(path)?;
        let apply = || -> Result<(), PortError> {
            for (file, text) in &record.rewrites {
                fs::write(path.join(file), text)
                    .map_err(|e| failed(format!("write {file}: {e}")))?;
                #[cfg(test)]
                if self.renumber_stop(path, "yard-renumber-stop")? {
                    return Err(failed("test interruption".into()));
                }
                self.git(path, &["add", "--", file])?;
            }
            for (from, to) in &record.moves {
                if let Some(parent) = path.join(to).parent() {
                    fs::create_dir_all(parent).map_err(|e| failed(e.to_string()))?;
                }
                self.git(path, &["mv", "--", from, to])?;
            }
            let mut args = vec!["commit", "--quiet", "--only"];
            if &record.head == merge {
                args.extend(["--amend", "--no-edit"]);
            } else {
                args.extend(["-m", RENUMBER_MESSAGE]);
            }
            args.push("--");
            args.extend(record.files.iter().map(|file| file.path.as_str()));
            self.git(path, &args)?;
            Ok(())
        };
        if let Err(error) = apply() {
            #[cfg(test)]
            if self.renumber_stop(path, "yard-renumber-stop")? {
                return Err(error);
            }
            self.restore_renumber(path, &record)?;
            fs::remove_file(journal).map_err(|e| failed(e.to_string()))?;
            return Err(error);
        }
        #[cfg(test)]
        if self.renumber_stop(path, "yard-renumber-stop-committed")? {
            return Err(failed("test interruption after commit".into()));
        }
        fs::remove_file(journal).map_err(|e| failed(e.to_string()))?;
        Ok(Some(Renumbered {
            commit: self.head(path)?,
            renumbers: record.renumbers,
        }))
    }

    #[cfg(test)]
    fn renumber_stop(&self, path: &Path, name: &str) -> Result<bool, PortError> {
        Ok(path
            .join(self.git(path, &["rev-parse", "--git-path", name])?)
            .exists())
    }
}
