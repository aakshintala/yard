//! [`super::seed_repo`]'s repos copied from one template per process
//! (t-853), rather than made with a dozen git commands each time.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The git configs that name the seeding dir by its absolute path: the
/// clone's `origin` and the worker bare's `origin`.
const CONFIGS: &[&str] = &[
    "worker/clones/example/widgets/.git/config",
    "worker/bare/example/widgets/config",
];

/// What `make` leaves in a dir, made once per process in a template dir,
/// copied into `dir` with every mode kept and the template's path in the
/// git configs replaced by `dir`.
pub(super) fn from_template(dir: &Path, make: fn(&Path)) {
    static TEMPLATE: OnceLock<PathBuf> = OnceLock::new();
    let template = TEMPLATE.get_or_init(|| {
        let template = crate::testing::temp_path("seed-repo-template");
        fs::create_dir_all(&template).unwrap();
        make(&template);
        template
    });
    copy_tree(template, dir);
    let (from, to) = (template.to_str().unwrap(), dir.to_str().unwrap());
    for config in CONFIGS {
        let path = dir.join(config);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace(from, to)).unwrap();
    }
}

/// Copy everything under `from` into `to`, keeping each file's mode and the
/// mode of each dir it makes.
fn copy_tree(from: &Path, to: &Path) {
    let made = !to.exists();
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            copy_tree(&entry.path(), &target);
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(entry.path()).unwrap(), &target).unwrap();
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
    // A dir already there (the seeding dir itself) keeps its own mode.
    if made {
        let mode = fs::metadata(from).unwrap().permissions().mode();
        fs::set_permissions(to, fs::Permissions::from_mode(mode)).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{seed_repo, seed_repo_fresh};
    use super::*;
    use crate::testing::TempDir;

    fn git_out(dir: &Path, args: &[&str]) -> String {
        let out = crate::testing::command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// What a test reads of a seeded dir, with the dir's own path as `<dir>`.
    fn seen(dir: &Path) -> Vec<String> {
        let clone = dir.join("worker/clones/example/widgets");
        let bare = dir.join("worker/bare/example/widgets");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let lines = [
            git_out(&clone, &["remote", "get-url", "origin"]),
            git_out(&bare, &["remote", "get-url", "origin"]),
            git_out(&clone, &["log", "--format=%s", "main"]),
            git_out(&dir.join("remote.git"), &["log", "--format=%s", "main"]),
            git_out(&clone, &["config", "user.name"]),
            git_out(&clone, &["status", "--porcelain"]),
            fs::read_to_string(clone.join("README")).unwrap(),
            format!("{:o}", mode(&dir.join("worker/bare"))),
        ];
        let at = dir.to_str().unwrap();
        lines.iter().map(|line| line.replace(at, "<dir>")).collect()
    }

    #[test]
    fn a_seeding_dir_keeps_its_own_mode_whatever_the_templates_is() {
        let from = TempDir::new("seed", "mode-from");
        fs::set_permissions(&*from, fs::Permissions::from_mode(0o775)).unwrap();
        fs::create_dir(from.join("sub")).unwrap();
        fs::set_permissions(from.join("sub"), fs::Permissions::from_mode(0o750)).unwrap();
        let to = TempDir::new("seed", "mode-to");
        fs::set_permissions(&*to, fs::Permissions::from_mode(0o700)).unwrap();
        copy_tree(&from, &to);
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&to), 0o700);
        assert_eq!(mode(&to.join("sub")), 0o750);
    }

    #[test]
    fn a_seeded_dir_stays_private_and_its_bare_root_is_accepted_by_the_worker() {
        let dir = TempDir::new("seed", "private");
        fs::set_permissions(&*dir, fs::Permissions::from_mode(0o700)).unwrap();
        seed_repo(&dir);
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        crate::worker::config::bare_root(&dir.join("worker/bare")).unwrap();
    }

    #[test]
    fn a_seeded_repo_from_the_template_reads_as_one_made_with_git() {
        let copied = TempDir::new("seed", "copied");
        seed_repo(&copied);
        let made = TempDir::new("seed", "made");
        seed_repo_fresh(&made);
        assert_eq!(seen(&copied), seen(&made));
        // The copy pushes to its own remote, not the template's.
        let clone = copied.join("worker/clones/example/widgets");
        fs::write(clone.join("README"), "changed\n").unwrap();
        super::super::git(&clone, &["commit", "--quiet", "-am", "second"]);
        super::super::git(&clone, &["push", "--quiet", "origin", "main"]);
        let remote = git_out(&copied.join("remote.git"), &["log", "--format=%s", "main"]);
        assert_eq!(remote, "second\nfirst");
    }
}
