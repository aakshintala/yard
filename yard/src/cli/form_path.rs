//! `yard job end --form <file>`: the file must sit outside the job's
//! worktree (`docs/design/contracts.md`, the `job.ended` row). yard commits
//! a build's or fix's tree with every untracked file in it, so a form left
//! there would land in the pull request; and the tree of a review or verify
//! is reset before yard reads it. A job writes its form under `$TMPDIR`.

use std::path::{Path, PathBuf};

use super::CliError;

/// The environment variable yard sets in a model job: the job's worktree.
const WORKTREE_ENV: &str = "YARD_WORKTREE";

/// `form`, for [`super::request`] to read, once [`refuse_in_worktree`]
/// passes it against the job's worktree (`YARD_WORKTREE`). A caller with
/// none, a job with no worktree, is not checked.
pub(super) fn checked(
    form: &mut Option<PathBuf>,
) -> Result<Option<&mut Option<PathBuf>>, CliError> {
    if let (Some(path), Some(root)) = (form.as_deref(), std::env::var_os(WORKTREE_ENV))
        && !root.is_empty()
    {
        let cwd = std::env::current_dir().map_err(CliError::Body)?;
        refuse_in_worktree(path, &cwd, Path::new(&root))?;
    }
    Ok(Some(form))
}

/// Refuse `form` (relative to `cwd`) when it resolves inside `worktree`,
/// the job's worktree, wherever `cwd` is; symlinks and `..` included. A
/// file that does not exist yet is resolved by its parent. `-` (stdin), a
/// worktree that cannot be resolved and a path whose parent does not exist
/// pass: the last fails when the file is read.
pub(super) fn refuse_in_worktree(form: &Path, cwd: &Path, worktree: &Path) -> Result<(), CliError> {
    if form.as_os_str() == "-" {
        return Ok(());
    }
    let Ok(root) = std::fs::canonicalize(worktree) else {
        return Ok(());
    };
    let Some(resolved) = resolve(&cwd.join(form)) else {
        return Ok(());
    };
    match resolved.starts_with(&root) {
        true => Err(CliError::Usage(format!(
            "--form {} resolves to {}, inside the job's worktree {}: yard commits what is \
             left there, so write the form under $TMPDIR and run it again",
            form.display(),
            resolved.display(),
            root.display()
        ))),
        false => Ok(()),
    }
}

/// `path` with every symlink and `..` resolved; a file not there yet is
/// its resolved parent joined with its name.
fn resolve(path: &Path) -> Option<PathBuf> {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return Some(resolved);
    }
    let name = path.file_name()?;
    let parent = path.parent()?;
    std::fs::canonicalize(parent)
        .ok()
        .map(|parent| parent.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TempDir, command};

    /// A git checkout and a directory beside it, in a fresh temp dir the
    /// returned guard removes when the test ends.
    fn checkout(name: &str) -> (TempDir, PathBuf, PathBuf) {
        let base = TempDir::new("form-path", name);
        let tree = base.join("tree");
        let outside = base.join("tmp");
        std::fs::create_dir_all(tree.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let init = command("git")
            .arg("init")
            .arg("-q")
            .arg(&tree)
            .status()
            .unwrap();
        assert!(init.success());
        (base, tree, outside)
    }

    fn refusal(form: &Path, cwd: &Path, tree: &Path) -> String {
        refuse_in_worktree(form, cwd, tree).unwrap_err().to_string()
    }

    #[test]
    fn a_form_inside_the_worktree_is_refused_naming_both_paths() {
        let (_base, tree, _) = checkout("inside");
        let root = std::fs::canonicalize(&tree).unwrap();
        let typed = tree.join("x.json");
        let text = refusal(&typed, &tree, &tree);
        assert!(
            text.contains(&format!("--form {}", typed.display())),
            "{text}"
        );
        assert!(
            text.contains(&format!("resolves to {}", root.join("x.json").display())),
            "{text}"
        );
        assert!(text.contains("$TMPDIR"), "{text}");
        // Relative, from a subdirectory, and a file that already exists.
        std::fs::write(tree.join("sub/form.json"), "{}").unwrap();
        let text = refusal(Path::new("form.json"), &tree.join("sub"), &tree);
        assert!(
            text.contains(&format!(
                "resolves to {}",
                root.join("sub/form.json").display()
            )),
            "{text}"
        );
    }

    #[test]
    fn dot_dot_and_symlinks_into_the_worktree_are_refused() {
        let (_base, tree, outside) = checkout("links");
        let root = std::fs::canonicalize(&tree).unwrap();
        // `..` that climbs out and back in.
        let climbed = tree.join("sub/../../tree/x.json");
        let text = refusal(&climbed, &tree.join("sub"), &tree);
        assert!(
            text.contains(&format!("resolves to {}", root.join("x.json").display())),
            "{text}"
        );
        // A symlinked directory outside that points into the tree.
        std::os::unix::fs::symlink(&tree, outside.join("link")).unwrap();
        let text = refusal(&outside.join("link/x.json"), &tree, &tree);
        assert!(
            text.contains(&format!("resolves to {}", root.join("x.json").display())),
            "{text}"
        );
    }

    #[test]
    fn a_form_outside_the_worktree_or_on_stdin_passes() {
        let (_base, tree, outside) = checkout("outside");
        assert!(refuse_in_worktree(&outside.join("x.json"), &tree, &tree).is_ok());
        assert!(refuse_in_worktree(Path::new("../tmp/x.json"), &tree, &tree).is_ok());
        assert!(refuse_in_worktree(Path::new("-"), &tree, &tree).is_ok());
        // A caller in another directory than the job's worktree is judged by
        // the job's worktree, not its own.
        assert!(refuse_in_worktree(Path::new("x.json"), &outside, &tree).is_ok());
    }

    /// The job's worktree decides, not the directory the command runs in:
    /// a job that `cd`s away still cannot hand in a form inside its tree.
    #[test]
    fn a_job_run_from_elsewhere_is_still_refused_for_a_form_in_its_worktree() {
        let (_base, tree, outside) = checkout("elsewhere");
        let text = refusal(&tree.join("x.json"), &outside, &tree);
        assert!(text.contains("inside the job's worktree"), "{text}");
        let text = refusal(Path::new("../tree/x.json"), &outside, &tree);
        assert!(text.contains("inside the job's worktree"), "{text}");
    }

    /// The request `yard job end` sends is refused before yardd is asked,
    /// for a form in the worktree `YARD_WORKTREE` names; a job with no `YARD_WORKTREE` is not checked.
    #[test]
    fn job_end_with_a_form_in_the_worktree_is_refused() {
        let (_base, tree, _) = checkout("request");
        let form = tree.join("x.json");
        let form = form.to_str().unwrap();
        let cli = super::super::Cli::try_parse_from([
            "yard",
            "job",
            "end",
            "done",
            "--form",
            form,
            "--job",
            "t-1-build",
        ])
        .unwrap();
        // SAFETY: no other test in this module reads or sets this variable.
        unsafe { std::env::set_var(WORKTREE_ENV, &tree) };
        let text = super::super::request(&cli.command).unwrap_err().to_string();
        unsafe { std::env::remove_var(WORKTREE_ENV) };
        assert!(
            text.contains(&format!("--form {form} resolves to")),
            "{text}"
        );
        assert!(text.contains("write the form under $TMPDIR"), "{text}");
    }

    /// The build and fix briefs, the generic ones and yard's own, tell the
    /// job to keep its form and scratch under `$TMPDIR`, out of the tree.
    #[test]
    fn the_build_and_fix_briefs_send_the_form_and_scratch_to_tmpdir() {
        let sentence = "Write the form, and every log, patch or other scratch file, under \
                        `$TMPDIR`, never in the worktree: yard commits every file left in the \
                        worktree, and `yard job end` refuses a form inside it.";
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for dir in ["briefs", "deploy/briefs/yard"] {
            for name in ["build.md", "fix.md"] {
                let brief = std::fs::read_to_string(root.join(dir).join(name)).unwrap();
                assert!(brief.contains(sentence), "{dir}/{name}");
            }
        }
    }

    /// Yard's own build and fix briefs say what an app screenshot is, and
    /// write the PNGs under `$TMPDIR`, out of the tree (t-911, D-911-1).
    #[test]
    fn yards_build_and_fix_briefs_write_app_screenshots_to_tmpdir() {
        let line = "Screenshots of an app screen, on the phone or the Mac, mean the PNGs the \
                    app's headless drawing tests write: `yard slot run -- env \
                    SCREENSHOTS=\"$TMPDIR/shots\" cargo test` in `app/` writes `<drawing>.png` for each kept drawing.";
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for name in ["build.md", "fix.md"] {
            let brief = std::fs::read_to_string(root.join("deploy/briefs/yard").join(name));
            assert!(brief.unwrap().contains(line), "{name}");
        }
    }
}
