//! `yard job end --form <file>`: the file must sit outside the job's
//! worktree (`docs/design/contracts.md`, the `job.ended` row). yard commits
//! a build's or fix's tree with every untracked file in it, so a form left
//! there would land in the pull request; and the tree of a review or verify
//! is reset before yard reads it. A job writes its form under `$TMPDIR`.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::CliError;

/// `form`, for [`super::request`] to read, once [`refuse_in_worktree`]
/// passes it from the current directory.
pub(super) fn checked(
    form: &mut Option<PathBuf>,
) -> Result<Option<&mut Option<PathBuf>>, CliError> {
    if let Some(path) = form.as_deref() {
        refuse_in_worktree(path, &std::env::current_dir().map_err(CliError::Body)?)?;
    }
    Ok(Some(form))
}

/// Refuse `form` when it resolves inside the git checkout that holds `cwd`,
/// symlinks and `..` included. A file that does not exist yet is resolved
/// by its parent. `-` (stdin), a caller outside any checkout and a path
/// whose parent does not exist pass: the last fails when the file is read.
pub(super) fn refuse_in_worktree(form: &Path, cwd: &Path) -> Result<(), CliError> {
    if form.as_os_str() == "-" {
        return Ok(());
    }
    let Some(root) = worktree_root(cwd) else {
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

/// The canonical top of the git checkout `cwd` is in, if any.
fn worktree_root(cwd: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let top = String::from_utf8(out.stdout).ok()?;
    std::fs::canonicalize(top.trim_end_matches(['\n', '\r'])).ok()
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

    /// A git checkout and a directory beside it, in a fresh temp dir.
    fn checkout(name: &str) -> (PathBuf, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("yard-form-path-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let tree = base.join("tree");
        let outside = base.join("tmp");
        std::fs::create_dir_all(tree.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let init = Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(&tree)
            .status()
            .unwrap();
        assert!(init.success());
        (tree, outside)
    }

    fn refusal(form: &Path, cwd: &Path) -> String {
        refuse_in_worktree(form, cwd).unwrap_err().to_string()
    }

    #[test]
    fn a_form_inside_the_worktree_is_refused_naming_both_paths() {
        let (tree, _) = checkout("inside");
        let root = std::fs::canonicalize(&tree).unwrap();
        let typed = tree.join("x.json");
        let text = refusal(&typed, &tree);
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
        let text = refusal(Path::new("form.json"), &tree.join("sub"));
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
        let (tree, outside) = checkout("links");
        let root = std::fs::canonicalize(&tree).unwrap();
        // `..` that climbs out and back in.
        let climbed = tree.join("sub/../../tree/x.json");
        let text = refusal(&climbed, &tree.join("sub"));
        assert!(
            text.contains(&format!("resolves to {}", root.join("x.json").display())),
            "{text}"
        );
        // A symlinked directory outside that points into the tree.
        std::os::unix::fs::symlink(&tree, outside.join("link")).unwrap();
        let text = refusal(&outside.join("link/x.json"), &tree);
        assert!(
            text.contains(&format!("resolves to {}", root.join("x.json").display())),
            "{text}"
        );
    }

    #[test]
    fn a_form_outside_the_worktree_or_on_stdin_passes() {
        let (tree, outside) = checkout("outside");
        assert!(refuse_in_worktree(&outside.join("x.json"), &tree).is_ok());
        assert!(refuse_in_worktree(Path::new("../tmp/x.json"), &tree).is_ok());
        assert!(refuse_in_worktree(Path::new("-"), &tree).is_ok());
        // A caller in no checkout has no worktree to keep clean.
        assert!(refuse_in_worktree(Path::new("x.json"), &outside).is_ok());
    }

    /// The request `yard job end` sends is refused before yardd is asked,
    /// for a form in the checkout the command runs in.
    #[test]
    fn job_end_with_a_form_in_the_worktree_is_refused() {
        let cwd = std::env::current_dir().unwrap();
        let root = worktree_root(&cwd).expect("the tests run in a git checkout");
        let form = root.join("x.json");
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
        let text = super::super::request(&cli.command).unwrap_err().to_string();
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
}
