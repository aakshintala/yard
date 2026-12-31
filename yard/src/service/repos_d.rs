//! Writing one repo's file in `repos.d` and putting it in force with no
//! restart (`docs/design/repo-policy.md`, section 2, "A write").
//!
//! Holds: the write: staged beside its target, checked with the whole
//! config, the replaced file kept in `repos.d/previous`, renamed into place
//! and reloaded; on any failure the old file is put back. It keeps no
//! journal: the file is checked before the rename and `yardd` reads it at
//! start, so after a crash the file and what is in force agree.
//!
//! Edit it for: How a repo's file is written, checked or put back. Who may
//! change a repo's rules, and asking the owner, belong to its callers.

#![cfg_attr(
    not(test),
    expect(dead_code, reason = "the rules card, t-3126's next slice, calls it")
)]

use std::io::{ErrorKind, Result as IoResult, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use super::{Shared, reload};
use crate::config::{Candidate, Live, REPOS_DIR};
use crate::store::Store;

/// The directory under `repos.d` that keeps each file's last good copy.
const PREVIOUS_DIR: &str = "previous";

/// Make `text` the whole of `repo`'s file in `repos.d` and put it in force,
/// as `by`. Returns the changed keys' names. On an error the old file is
/// back and nothing changed, unless the error says it could not be put back.
pub(super) fn write(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
    repo: &str,
    text: &str,
) -> Result<Vec<String>, String> {
    write_with(live, store, shared, by, repo, text, |from, to| {
        std::fs::rename(from, to)
    })
}

/// [`write`], with `rename` to put the staged file in place.
fn write_with(
    live: &Live,
    store: &Store,
    shared: &Shared,
    by: &str,
    repo: &str,
    text: &str,
    rename: impl FnOnce(&Path, &Path) -> IoResult<()>,
) -> Result<Vec<String>, String> {
    let held = reload::hold();
    let source = live
        .get()
        .source
        .clone()
        .ok_or("yardd's config was not read from a file, so it has no repos.d")?;
    let name = file_name(repo)?;
    let dir = source.parent().unwrap_or(Path::new("/")).join(REPOS_DIR);
    let kept_dir = dir.join(PREVIOUS_DIR);
    let (target, kept) = (dir.join(&name), kept_dir.join(&name));
    folder(&dir).map_err(at(&dir))?;
    folder(&kept_dir).map_err(at(&kept_dir))?;
    let old = read(&target).map_err(at(&target))?;
    let older = read(&kept).map_err(at(&kept))?;

    let staged = stage(&target, text.as_bytes()).map_err(at(&target))?;
    let candidate = Candidate {
        target: &target,
        staged: &staged,
    };
    if let Err(error) = reload::check_candidate(live, store, &source, &candidate) {
        let _ = std::fs::remove_file(&staged);
        return Err(error);
    }

    let mut renamed = false;
    let result = (|| {
        if let Some(old) = &old {
            put(&kept, old).map_err(at(&kept))?;
        }
        rename(&staged, &target).map_err(at(&target))?;
        renamed = true;
        sync(&dir).map_err(at(&dir))?;
        reload::reload_held(&held, live, store, shared, by)
    })();
    result.map_err(|error| {
        let _ = std::fs::remove_file(&staged);
        let mut error = error;
        let files = [(&target, &old, renamed), (&kept, &older, old.is_some())];
        for (path, bytes, touched) in files {
            if touched && let Err(failed) = restore(path, bytes.as_deref()) {
                error += &format!("; {} could not be put back: {failed}", path.display());
            }
        }
        error
    })
}

/// The name of `repo`'s file. Load ignores dotfiles, so an owner that starts
/// with a dot has none.
fn file_name(repo: &str) -> Result<String, String> {
    match repo.split_once('/') {
        Some((owner, name))
            if !owner.is_empty()
                && !owner.starts_with('.')
                && !name.is_empty()
                && !name.contains('/') =>
        {
            Ok(format!("{owner}--{name}.toml"))
        }
        _ => Err(format!("{repo:?} is not a repo's owner/name")),
    }
}

fn at(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

/// Make `dir` if it is missing, mode 2750: its files take its group, whose
/// members read them. One that is there keeps its mode.
fn folder(dir: &Path) -> IoResult<()> {
    match std::fs::create_dir(dir) {
        Ok(()) => std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o2750)),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

fn read(path: &Path) -> IoResult<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Write `bytes`, synced and mode 0640, to a dotfile beside `target`, which
/// load does not read. One a crash left behind is replaced.
fn stage(target: &Path, bytes: &[u8]) -> IoResult<PathBuf> {
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let staged = target.with_file_name(format!(".{name}.new"));
    match std::fs::remove_file(&staged) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o640)
        .open(&staged)?;
    let filled = file
        // The umask may have taken the group's read.
        .set_permissions(std::fs::Permissions::from_mode(0o640))
        .and_then(|()| file.write_all(bytes))
        .and_then(|()| file.sync_all());
    if let Err(error) = filled {
        let _ = std::fs::remove_file(&staged);
        return Err(error);
    }
    Ok(staged)
}

/// Replace `path` with `bytes` in one step.
fn put(path: &Path, bytes: &[u8]) -> IoResult<()> {
    let staged = stage(path, bytes)?;
    std::fs::rename(&staged, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })?;
    path.parent().map_or(Ok(()), sync)
}

/// Put back what `path` held: `bytes`, or no file.
fn restore(path: &Path, bytes: Option<&[u8]>) -> IoResult<()> {
    match bytes {
        Some(bytes) => put(path, bytes),
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => path.parent().map_or(Ok(()), sync),
        },
    }
}

fn sync(dir: &Path) -> IoResult<()> {
    std::fs::File::open(dir)?.sync_all()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::service::reload::tests::{live, reload, server, write as write_config};
    use crate::service::server::Response;
    use crate::testing::TempDir;

    const REPO: &str = "example/widgets";
    const FILE: &str = "example--widgets.toml";

    /// A `yardd` whose repo has its `required_checks` in `repos.d`, not in
    /// the main file.
    struct Yard {
        dir: TempDir,
        live: Live,
        store: Store,
        shared: Shared,
    }

    fn rules(checks: &str) -> String {
        format!("repo = \"example/widgets\"\nrequired_checks = [{checks}]\n")
    }

    fn yard(name: &str) -> Yard {
        let dir = TempDir::new("repos-d", name);
        let path = write_config(dir.path(), |text| {
            text.replacen("required_checks = [\"ci\"]\n", "", 1)
        });
        let live = live(&path);
        server(&live);
        let clock = Arc::new(crate::ports::clock::SystemClock);
        let store = Store::open_configured(&live.get(), clock).unwrap();
        Yard {
            dir,
            live,
            store,
            shared: Shared::new(1),
        }
    }

    impl Yard {
        fn repos_d(&self) -> PathBuf {
            self.dir.path().join("repos.d")
        }

        fn write(&self, text: &str) -> Result<Vec<String>, String> {
            self.write_with(text, |from, to| std::fs::rename(from, to))
        }

        fn write_with(
            &self,
            text: &str,
            rename: impl FnOnce(&Path, &Path) -> IoResult<()>,
        ) -> Result<Vec<String>, String> {
            let (live, store, shared) = (&self.live, &self.store, &self.shared);
            super::write_with(live, store, shared, "chief", REPO, text, rename)
        }

        /// Every file under `repos.d` with its text.
        fn files(&self) -> Vec<(String, String)> {
            let mut files = Vec::new();
            for (at, dir) in [
                ("", self.repos_d()),
                ("previous/", self.repos_d().join("previous")),
            ] {
                for entry in std::fs::read_dir(dir).unwrap() {
                    let entry = entry.unwrap();
                    if entry.file_type().unwrap().is_file() {
                        let name = entry.file_name().into_string().unwrap();
                        let text = std::fs::read_to_string(entry.path()).unwrap();
                        files.push((format!("{at}{name}"), text));
                    }
                }
            }
            files.sort();
            files
        }

        fn in_force(&self) -> Vec<String> {
            self.live.get().repos[REPO].required_checks.clone()
        }

        fn mode(&self, path: &str) -> u32 {
            let path = self.repos_d().join(path);
            std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
        }
    }

    fn file(name: &str, checks: &str) -> (String, String) {
        (name.to_string(), rules(checks))
    }

    #[test]
    fn a_write_is_in_force_readable_by_the_group_and_keeps_the_file_it_replaced() {
        let yard = yard("good");
        yard.write(&rules("\"one\"")).unwrap();
        assert_eq!(yard.files(), [file(FILE, "\"one\"")]);
        // As a crash before the rename leaves it.
        std::fs::write(yard.repos_d().join(format!(".{FILE}.new")), "half a fi").unwrap();
        let changed = yard.write(&rules("\"two\"")).unwrap();
        assert_eq!(changed, ["repos.\"example/widgets\".required_checks"]);
        assert_eq!(yard.in_force(), ["two"]);
        let kept = format!("previous/{FILE}");
        assert_eq!(
            yard.files(),
            [file(FILE, "\"two\""), file(&kept, "\"one\"")]
        );
        let modes = ["", "previous", FILE, &kept].map(|path| yard.mode(path));
        assert_eq!(modes, [0o2750, 0o2750, 0o640, 0o640]);
        assert_eq!(
            yard.store.rules_changes().unwrap()[1],
            json!({
                "repo": "example/widgets",
                "before": {"required_checks": ["one"]},
                "after": {"required_checks": ["two"]},
                "by": "chief",
            })
        );
    }

    /// Whichever step fails, the files, what is in force and the record are
    /// as they were.
    #[test]
    fn a_failed_write_changes_nothing() {
        let yard = yard("failed");
        yard.write(&rules("\"one\"")).unwrap();
        yard.write(&rules("\"two\"")).unwrap();
        let before = yard.files();
        let unchanged = |error: String, says: &str| {
            assert!(error.contains(says), "{error}");
            assert_eq!(yard.files(), before);
            assert_eq!(yard.in_force(), ["two"]);
            assert_eq!(yard.store.rules_changes().unwrap().len(), 2);
        };

        // Loads alone, but not with the main file, which sets `check`.
        let clash = rules("\"three\"") + "check = \"true\"\n";
        unchanged(
            yard.write_with(&clash, |_, _| panic!("renamed an unchecked file"))
                .unwrap_err(),
            "example--widgets.toml",
        );
        unchanged(
            yard.write_with(&rules("\"three\""), |_, _| {
                Err(std::io::Error::other("no rename"))
            })
            .unwrap_err(),
            "no rename",
        );
        // The reload after the rename is refused.
        let config = yard.dir.path().join("yard.toml");
        let text = std::fs::read_to_string(&config).unwrap();
        unchanged(
            yard.write_with(&rules("\"three\""), |from, to| {
                std::fs::write(&config, "not toml").unwrap();
                std::fs::rename(from, to)
            })
            .unwrap_err(),
            "yard.toml",
        );
        std::fs::write(&config, text).unwrap();
        yard.write(&rules("\"three\"")).unwrap();
        assert_eq!(yard.in_force(), ["three"]);
    }

    #[test]
    fn a_failed_first_write_leaves_no_file() {
        let yard = yard("first");
        let config = yard.dir.path().join("yard.toml");
        yard.write_with(&rules("\"one\""), |from, to| {
            std::fs::write(&config, "not toml").unwrap();
            std::fs::rename(from, to)
        })
        .unwrap_err();
        assert_eq!(yard.files(), []);
    }

    /// `yardd` dies between the rename and the reload: its next start puts
    /// the written file in force, and the next write works.
    #[test]
    fn a_start_after_a_crash_has_the_written_file_in_force() {
        let mut yard = yard("crash");
        yard.write(&rules("\"one\"")).unwrap();
        let crash = std::panic::AssertUnwindSafe(|| {
            yard.write_with(&rules("\"two\""), |from, to| {
                std::fs::rename(from, to).unwrap();
                panic!("yardd died");
            })
        });
        std::panic::catch_unwind(crash).unwrap_err();
        assert_eq!(yard.in_force(), ["one"]);
        yard.live = live(&yard.dir.path().join("yard.toml"));
        assert_eq!(yard.in_force(), ["two"]);
        yard.write(&rules("\"three\"")).unwrap();
        assert_eq!(yard.in_force(), ["three"]);
    }

    #[test]
    fn a_repo_that_names_no_file_load_reads_is_refused() {
        let yard = yard("names");
        for repo in ["widgets", "a/b/c", "/widgets", "example/", ".a/b", "../b"] {
            let error =
                super::write(&yard.live, &yard.store, &yard.shared, "chief", repo, "").unwrap_err();
            assert!(error.contains("owner/name"), "{repo}: {error}");
        }
    }

    /// A person with root edits the file and runs `yard config reload`.
    #[test]
    fn a_hand_edit_is_recorded_and_posted_to_the_repos_role_once_its_reload_applies() {
        let yard = yard("by-hand");
        let server = server(&yard.live);
        yard.write(&rules("\"one\"")).unwrap();
        let last = yard.store.posts_after(0).unwrap().last().unwrap().id;
        let edited = rules("\"two\"") + "merge_approval = \"none\"\n";
        std::fs::write(yard.repos_d().join(FILE), edited).unwrap();

        // A post that cannot be written refuses the reload and its records.
        let db = rusqlite::Connection::open(&yard.live.get().database).unwrap();
        db.execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON posts
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
        let reloads = yard.store.config_reloads().unwrap().len();
        match reload(&server) {
            Response::Error(error) => assert!(error.to_string().contains("disk full"), "{error}"),
            Response::Ok(output) => panic!("{}", output.text),
        }
        assert_eq!(yard.store.config_reloads().unwrap().len(), reloads);
        assert_eq!(yard.store.rules_changes().unwrap().len(), 1);
        assert_eq!(yard.in_force(), ["one"]);
        db.execute_batch("DROP TRIGGER full").unwrap();

        if let Response::Error(error) = reload(&server) {
            panic!("{error}");
        }
        assert_eq!(
            yard.store.rules_changes().unwrap()[1..],
            [json!({
                "repo": "example/widgets",
                "before": {"required_checks": ["one"], "merge_approval": null},
                "after": {"required_checks": ["two"], "merge_approval": "none"},
                "by": "admin",
            })]
        );
        let posts = yard.store.posts_after(last).unwrap();
        let [post] = &posts[..] else {
            panic!("{posts:?}")
        };
        assert_eq!(post.addressee, "flywheel");
        assert_eq!(
            post.body,
            "The rules of example/widgets changed\n\n\
             A config reload by admin changed:\n\
             - required_checks: was [\"one\"], now [\"two\"]\n\
             - merge_approval: was not set, now \"none\""
        );
        // The same file again changes no rule, so it says nothing.
        assert!(matches!(reload(&server), Response::Ok(_)));
        assert_eq!(yard.store.posts_after(last).unwrap().len(), 1);
    }
}
