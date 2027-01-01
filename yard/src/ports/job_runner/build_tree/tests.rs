//! A shared target directory against real git and cargo: each tree links its
//! own workspace crates, third-party ones stay built (D-1171-1).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::*;

mod reuse_evidence;

/// A fresh scratch directory, removed when the test ends.
pub(crate) fn scratch(name: &str) -> crate::testing::TempDir {
    crate::testing::TempDir::new("build-tree", name)
}

/// A git worktree at `dir` holding the package `same` 0.1.0, whose binary
/// prints `says`, with an optional path dependency outside it and its lock
/// file.
pub(crate) fn tree(dir: &Path, says: &str, dep: Option<&Path>) {
    fs::create_dir_all(dir.join("src")).unwrap();
    let dep = dep.map_or(String::new(), |dep| {
        format!(
            "[dependencies]\ndep = {{ path = {:?} }}\n",
            dep.display().to_string()
        )
    });
    fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"same\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n{dep}"),
    )
    .unwrap();
    fs::write(dir.join(".gitignore"), "/target\n").unwrap();
    fs::write(
        dir.join("src/main.rs"),
        format!("fn main() {{ println!(\"{says}\"); }}\n"),
    )
    .unwrap();
    let init = crate::testing::command(crate::testing::git())
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(init.success());
    // The lock file a repo commits: a build that writes a new one is a new
    // tree to the next build.
    let lock = crate::testing::toolchain_command("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(dir)
        .envs(env())
        .output()
        .unwrap();
    assert!(
        lock.status.success(),
        "{}",
        String::from_utf8_lossy(&lock.stderr)
    );
}

/// A library crate outside every worktree: a third party's, to cargo.
fn dep(dir: &Path) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(dir.join("src/lib.rs"), "pub fn one() -> u8 { 1 }\n").unwrap();
}

pub(crate) fn age(path: &Path) {
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_546_300_800); // 2019
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(old)
        .unwrap();
}

pub(crate) fn env() -> Vec<(String, String)> {
    // The test's own build settings are not the scratch build's.
    vec![
        ("RUSTC_WRAPPER".to_string(), String::new()),
        ("CARGO_BUILD_RUSTC_WRAPPER".to_string(), String::new()),
    ]
}

/// [`env`] with a `cargo` first on its `PATH` that runs the shell `script`,
/// then, when that did not exit, the real cargo.
fn shimmed(root: &Path, script: &str) -> Vec<(String, String)> {
    shimmed_over(root, script, &crate::testing::find_tool("cargo").unwrap())
}

/// [`shimmed`] over the cargo at `real`, which runs with the host's own
/// `PATH`: a host's `cargo` may be a wrapper that runs the next `cargo` it
/// finds there, which must be the real one and not the shim again, without
/// end (t-1438).
fn shimmed_over(root: &Path, script: &str, real: &Path) -> Vec<(String, String)> {
    let bin = root.join("bin");
    let host = crate::testing::opt_in("PATH").unwrap();
    executable(
        &bin.join("cargo"),
        &format!("{script}PATH='{host}' exec '{}' \"$@\"\n", real.display()),
    );
    let path = crate::testing::path_with(&["cargo"]);
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path)));
    let mut env = env();
    env.push(("PATH".to_string(), path.unwrap().into_string().unwrap()));
    env
}

/// The shell `script` as a program at `path`.
fn executable(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{script}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// t-1438: on a host whose `cargo` is a wrapper that runs the next `cargo` on
/// `PATH`, a shimmed cargo reaches the real one. The wrapper here gives up
/// with 127 when it is run by itself again.
#[test]
fn a_shimmed_cargo_runs_a_wrapper_cargo_once() {
    let root = scratch("wrapper");
    let (one, target) = (root.join("one"), root.join("target"));
    tree(&one, "one", None);
    assert_eq!(build(&one, &target).0, Prepared::Fresh);
    fs::remove_file(target.join(RECORD)).unwrap();
    let wrapper = root.join("wrapper/cargo");
    executable(
        &wrapper,
        "[ -z \"$WRAPPED\" ] || exit 127\nWRAPPED=1 exec cargo \"$@\"\n",
    );
    let env = shimmed_over(&root, "", &wrapper);
    let prepared = prepare(&one, &one, &target, &env).unwrap();
    assert_eq!(prepared, Prepared::Cleaned(vec!["same@0.1.0".to_string()]));
}

/// `cargo run` in `dir` into `target`, as a slot's build runs it; what the
/// binary printed.
fn run(dir: &Path, target: &Path) -> String {
    let output = crate::testing::toolchain_command("cargo")
        .args(["run", "-q", "--offline"])
        .current_dir(dir)
        .envs(env())
        .env("CARGO_TARGET_DIR", target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "cargo run in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A build in the slot's directory: prepared, run, and recorded when it
/// passed.
fn build(dir: &Path, target: &Path) -> (Prepared, String) {
    let prepared = prepare(dir, dir, target, &env()).unwrap();
    let said = run(dir, target);
    ended(dir, target, 0).unwrap();
    (prepared, said)
}

/// The diagnosis's reproduction: crates `a` and `b` with one package name
/// and version, `b` printing A and `a` printing B, `a`'s source dated 2019.
/// Built in turn into one target directory, `a` used to print A, linking
/// `b`'s build; each now links its own source, either way round.
#[test]
fn two_trees_in_one_target_directory_each_link_their_own_source() {
    let root = scratch("two-trees");
    let (a, b, target) = (root.join("a"), root.join("b"), root.join("target"));
    tree(&b, "A", None);
    tree(&a, "B", None);
    age(&a.join("src/main.rs"));
    let (prepared, said) = build(&b, &target);
    assert_eq!(prepared, Prepared::Fresh);
    assert_eq!(said, "A");
    let (prepared, said) = build(&a, &target);
    assert_eq!(prepared, Prepared::Cleaned(vec!["same@0.1.0".to_string()]));
    assert_eq!(said, "B", "a linked b's build of the crate");
    age(&b.join("src/main.rs"));
    let (_, said) = build(&b, &target);
    assert_eq!(said, "A", "b linked a's build of the crate");
}

/// Each build of `dep`'s library in `target`, and when it was made.
fn rlibs(target: &Path) -> Vec<(PathBuf, SystemTime)> {
    fs::read_dir(target.join("debug/deps"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("libdep-") && name.ends_with(".rlib")
        })
        .map(|path| {
            let built = fs::metadata(&path).unwrap().modified().unwrap();
            (path, built)
        })
        .collect()
}

/// The same tree again cleans nothing; a build that did not pass leaves no
/// record, so the next build cleans; a dependency outside the workspace is
/// never cleaned.
#[test]
fn only_a_new_tree_or_an_unrecorded_build_cleans_and_dependencies_stay_built() {
    let root = scratch("same-tree");
    let (one, lib, target) = (root.join("one"), root.join("dep"), root.join("target"));
    dep(&lib);
    tree(&one, "one", Some(&lib));
    assert_eq!(build(&one, &target).0, Prepared::Fresh);
    let dep_built = rlibs(&target);
    assert_eq!(dep_built.len(), 1);
    assert_eq!(build(&one, &target).0, Prepared::Same);
    // Prepared, and the build never passed: no record is left.
    prepare(&one, &one, &target, &env()).unwrap();
    assert!(!target.join(RECORD).exists());
    let (prepared, _) = build(&one, &target);
    assert_eq!(prepared, Prepared::Cleaned(vec!["same@0.1.0".to_string()]));
    // An edit is a new tree.
    fs::write(
        one.join("src/main.rs"),
        "fn main() { println!(\"two\"); }\n",
    )
    .unwrap();
    let (prepared, said) = build(&one, &target);
    assert_eq!(prepared, Prepared::Cleaned(vec!["same@0.1.0".to_string()]));
    assert_eq!(said, "two");
    assert_eq!(rlibs(&target), dep_built, "the dependency was rebuilt");
}

/// t-1381: rustup picks cargo's toolchain from the directory it is run in,
/// not from `--manifest-path`. A workspace under the worktree with its own pin
/// (the app) is read and cleaned by cargo runs inside it: the one the
/// directory yard was started in picks may be too old to read its
/// dependencies, as the `cargo` standing in for rustup here is anywhere but
/// beside `pin`. An
/// inherited `RUSTUP_TOOLCHAIN` (`cargo test` sets one) would override the
/// pin, so both runs must go without it.
#[test]
fn a_clean_runs_cargo_from_the_workspace_it_cleans() {
    let root = scratch("own-dir");
    let (top, target) = (root.join("top"), root.join("target"));
    let app = top.join("app");
    tree(&app, "app", None);
    fs::remove_dir_all(app.join(".git")).unwrap();
    let init = crate::testing::command(crate::testing::git())
        .args(["init", "-q"])
        .current_dir(&top)
        .status()
        .unwrap();
    assert!(init.success());
    fs::write(app.join("pin"), "").unwrap();
    assert_eq!(run(&app, &target), "app");
    let env = shimmed(
        &root,
        "case \"$1\" in clean|metadata)\n\
         if [ ! -f pin ] || [ -n \"$RUSTUP_TOOLCHAIN\" ]; then\n\
         echo 'error: no matching package named `rune` found' >&2\n\
         echo 'help: if this error is too confusing you may wish to retry without `--offline`' >&2\n\
         exit 101\n\
         fi;; esac\n",
    );
    let prepared = prepare(&top, &top, &target, &env).unwrap();
    assert_eq!(prepared, Prepared::Cleaned(vec!["same@0.1.0".to_string()]));
}

/// A clean that fails, on crates whose build records cannot be removed either
/// (`.fingerprint` is a file here), starts the build cold (t-1457), and says
/// what cargo's `error:` line says, not the hint cargo ends on, however the
/// build's environment colours cargo (t-1381).
#[test]
fn a_failed_clean_gives_cargos_error_line() {
    let root = scratch("error-line");
    let (one, target) = (root.join("one"), root.join("target"));
    tree(&one, "one", None);
    assert_eq!(build(&one, &target).0, Prepared::Fresh);
    let manifest = fs::read_to_string(one.join("Cargo.toml")).unwrap();
    fs::write(
        one.join("Cargo.toml"),
        format!("{manifest}[dependencies]\nyard-no-such-crate = \"1\"\n"),
    )
    .unwrap();
    let records = target.join("debug/.fingerprint");
    fs::remove_dir_all(&records).unwrap();
    fs::write(&records, "").unwrap();
    let mut env = env();
    env.push(("CARGO_TERM_COLOR".to_string(), "always".to_string()));
    let prepared = prepare(&one, &one, &target, &env).unwrap();
    let Prepared::Removed(why) = prepared else {
        panic!("{prepared:?}");
    };
    assert!(
        why.contains("removing the crates' build records: "),
        "{why}"
    );
    assert!(why.contains("cargo clean in "), "{why}");
    assert!(
        why.ends_with(": error: no matching package named `yard-no-such-crate` found"),
        "{why}"
    );
    assert!(!target.join("debug").exists(), "old artifacts were kept");
}

/// t-1457: a second workspace whose clean fails has its own crates built
/// again, not judged fresh by their sources' file times.
#[test]
fn a_workspace_whose_clean_fails_has_its_crates_built_again() {
    let root = scratch("second-rebuilt");
    let (one, two, target) = (root.join("one"), root.join("two"), root.join("target"));
    for (dir, says) in [(&one, "one"), (&two, "two")] {
        tree(dir, says, None);
        let other = dir.join("research");
        tree(&other, says, None);
        fs::remove_dir_all(other.join(".git")).unwrap();
        fs::write(
            other.join("Cargo.toml"),
            "[package]\nname = \"research\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .unwrap();
    }
    age(&two.join("research/src/main.rs"));
    build(&one, &target);
    assert_eq!(run(&one.join("research"), &target), "one");
    let env = shimmed(
        &root,
        "case \"$1 $PWD\" in 'clean '*/research)\n\
         echo 'error: no matching package named `smol` found' >&2\n\
         exit 101;; esac\n",
    );
    let prepared = prepare(&two, &two, &target, &env).unwrap();
    assert_eq!(
        prepared,
        Prepared::Cleaned(vec!["same@0.1.0".to_string(), "research@0.1.0".to_string()])
    );
    assert_eq!(
        run(&two.join("research"), &target),
        "two",
        "linked the other tree's crate"
    );
}

/// What the inherited `RUSTUP_TOOLCHAIN` (`cargo test` sets one) built, it
/// cleans too: a build may run under it, and the pinned cargo's clean can
/// leave another version's artifacts behind.
#[test]
fn a_clean_also_runs_under_the_inherited_toolchain() {
    let Some(inherited) = crate::testing::opt_in("RUSTUP_TOOLCHAIN") else {
        eprintln!("skipped: no RUSTUP_TOOLCHAIN is set, so none is inherited");
        return;
    };
    let root = scratch("inherited");
    let (src, target) = (root.join("src"), root.join("target"));
    tree(&src, "A", None);
    fs::create_dir_all(target.join("debug")).unwrap();
    let ran = root.join("cleans");
    let env = shimmed(
        &root,
        &format!(
            "[ \"$1\" = clean ] && echo \"${{RUSTUP_TOOLCHAIN:-none}}\" >> '{}'\n",
            ran.display()
        ),
    );
    let prepared = prepare(&src, &src, &target, &env).unwrap();
    assert!(matches!(prepared, Prepared::Cleaned(_)), "{prepared:?}");
    let ran = fs::read_to_string(ran).unwrap();
    assert_eq!(ran, format!("{inherited}\nnone\n"));
}

/// The inherited toolchain built the last tree and cannot clean for this one
/// (its cargo cannot read the new tree's dependencies, say), and the pinned
/// cargo's clean exits 0 and leaves that build behind, as cargo 1.100's does
/// with 1.98's: a build under the inherited toolchain still links its own
/// source.
#[test]
fn a_clean_the_inherited_toolchain_fails_leaves_nothing_it_built() {
    if crate::testing::opt_in("RUSTUP_TOOLCHAIN").is_none() {
        eprintln!("skipped: no RUSTUP_TOOLCHAIN is set, so none is inherited");
        return;
    }
    let root = scratch("inherited-fails");
    let (one, two) = (root.join("one"), root.join("two"));
    let (lib, target) = (root.join("dep"), root.join("target"));
    dep(&lib);
    tree(&one, "one", Some(&lib));
    tree(&two, "two", Some(&lib));
    age(&two.join("src/main.rs"));
    assert_eq!(build(&one, &target).1, "one");
    let env = shimmed(
        &root,
        "[ \"$1\" = clean ] && { [ -z \"$RUSTUP_TOOLCHAIN\" ]; exit; }\n",
    );
    let prepared = prepare(&two, &two, &target, &env).unwrap();
    assert_eq!(prepared, Prepared::Cleaned(vec!["same@0.1.0".to_string()]));
    assert_eq!(run(&two, &target), "two", "linked the other tree's crate");
}

/// Both of cargo's layouts, with and without a target triple: the members'
/// records go; those of a package whose name only starts like one stay.
#[test]
fn the_members_records_are_removed_in_either_cargo_layout() {
    let root = scratch("units");
    let hash = "0123456789abcdef";
    let mut gone = Vec::new();
    let mut kept = Vec::new();
    for profile in ["debug", "some-triple/release"] {
        let profile = root.join(profile);
        gone.push(profile.join(format!(".fingerprint/same-{hash}")));
        gone.push(profile.join(format!("build/same/{hash}")));
        kept.push(profile.join(format!(".fingerprint/same-other-{hash}")));
        kept.push(profile.join(format!("build/same-other/{hash}")));
        kept.push(profile.join(format!("build/dep/{hash}")));
    }
    for dir in gone.iter().chain(&kept) {
        fs::create_dir_all(dir).unwrap();
    }
    remove_units(&root, &["same@0.1.0".to_string()]).unwrap();
    for dir in gone {
        assert!(!dir.exists(), "{} was kept", dir.display());
    }
    for dir in kept {
        assert!(dir.exists(), "{} was removed", dir.display());
    }
}

/// A directory that is not a git worktree has no tree: nothing is cleaned or
/// recorded.
#[test]
fn a_directory_outside_git_is_left_alone() {
    let root = scratch("no-git");
    let target = root.join("target");
    fs::create_dir_all(target.join("debug")).unwrap();
    assert_eq!(
        prepare(&root, &root, &target, &[]).unwrap(),
        Prepared::NoTree
    );
    ended(&root, &target, 0).unwrap();
    assert!(!target.join(RECORD).exists());
    assert!(target.join("debug").exists());
}

/// A manifest cargo cannot read leaves the workspace's crates unknown: the
/// clean cannot be done, so the directory is removed and the build is cold,
/// not allowed to reuse what it holds.
#[test]
fn a_failed_discovery_of_the_crates_removes_the_directory() {
    let root = scratch("bad-manifest");
    let (one, target) = (root.join("one"), root.join("target"));
    tree(&one, "one", None);
    assert_eq!(build(&one, &target).0, Prepared::Fresh);
    assert!(target.join("debug").exists());
    fs::create_dir_all(one.join("bad")).unwrap();
    fs::write(one.join("bad/Cargo.toml"), "this is [not toml\n").unwrap();
    let prepared = prepare(&one, &one, &target, &env()).unwrap();
    assert!(matches!(prepared, Prepared::Removed(_)), "{prepared:?}");
    assert!(!target.join("debug").exists(), "old artifacts were kept");
}

/// A git worktree whose tree cannot be computed is not a directory outside
/// git: what the target holds cannot be told from it, so it is removed.
#[test]
fn a_tree_that_cannot_be_read_removes_the_directory() {
    let root = scratch("bad-index");
    let (one, target) = (root.join("one"), root.join("target"));
    tree(&one, "one", None);
    assert_eq!(build(&one, &target).0, Prepared::Fresh);
    fs::write(one.join(".git/index"), "garbage").unwrap();
    let prepared = prepare(&one, &one, &target, &env()).unwrap();
    assert!(matches!(prepared, Prepared::Removed(_)), "{prepared:?}");
    assert!(!target.join("debug").exists());
    assert!(!target.join(RECORD).exists());
}

/// A build that edits its own sources (a check may) still records the tree it
/// began with: the next build at that head cleans nothing (D-1171-2).
#[test]
fn a_build_that_edits_its_sources_records_the_tree_it_began_with() {
    let root = scratch("edits");
    let (one, target) = (root.join("one"), root.join("target"));
    tree(&one, "one", None);
    assert_eq!(build(&one, &target).0, Prepared::Fresh);
    prepare(&one, &one, &target, &env()).unwrap();
    let main = one.join("src/main.rs");
    fs::write(&main, "fn main() { println!(\"edited\"); }\n").unwrap();
    ended(&one, &target, 0).unwrap();
    assert!(target.join(RECORD).exists());
    assert!(!target.join(".yard-tree.pending").exists());
    // Put back, the sources are the tree the build began with: nothing to clean.
    fs::write(&main, "fn main() { println!(\"one\"); }\n").unwrap();
    assert_eq!(build(&one, &target).0, Prepared::Same);
}

/// t-1259: the app's live tests build `yard` into `<target>/yard-live`, a
/// directory under the slot's target that `prepare` never cleans (it cleans
/// `<target>` itself), so a tree whose source is older than the artifact the
/// other tree built there links the other tree's crate.
#[test]
fn a_build_directory_under_the_target_is_cleaned_with_it() {
    let root = scratch("under-target");
    let (a, b, target) = (root.join("a"), root.join("b"), root.join("target"));
    let nested = target.join("yard-live");
    tree(&b, "A", None);
    tree(&a, "B", None);
    age(&a.join("src/main.rs"));
    build(&b, &target);
    assert_eq!(run(&b, &nested), "A");
    build(&a, &target);
    assert_eq!(run(&a, &nested), "B", "a linked b's build of the crate");
}

/// t-2115: the app's live tests make `<target>/yard-live` to hold their lock
/// before cargo runs there, and cargo writes `CACHEDIR.TAG` only into a
/// directory it makes itself.
#[test]
fn a_build_directory_made_before_cargo_ran_is_cleaned_too() {
    let root = scratch("made-before-cargo");
    let (a, b, target) = (root.join("a"), root.join("b"), root.join("target"));
    let nested = target.join("yard-live");
    tree(&b, "A", None);
    tree(&a, "B", None);
    age(&a.join("src/main.rs"));
    build(&b, &target);
    fs::create_dir_all(&nested).unwrap();
    assert_eq!(run(&b, &nested), "A");
    assert!(!nested.join("CACHEDIR.TAG").exists());
    build(&a, &target);
    assert_eq!(run(&a, &nested), "B", "a linked b's build of the crate");
}

/// t-2115: a nested target directory is one with cargo's tag or with a
/// profile directory of either cargo layout, which a build killed half way
/// has already made. A profile directory is not looked into, nor a symlink
/// followed.
#[test]
fn a_nested_target_directory_is_known_by_its_tag_or_a_profile() {
    let root = scratch("recognised");
    let target = root.join("target");
    let file = |path: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    };
    file("target/tagged/CACHEDIR.TAG");
    file("target/untagged/release/.cargo-lock");
    file("target/fingerprinted/debug/.fingerprint/same");
    file("target/debug/.cargo-lock");
    file("target/debug/inside/CACHEDIR.TAG");
    file("target/plain/notes/file");
    file("elsewhere/debug/.cargo-lock");
    let link = std::os::unix::fs::symlink::<PathBuf, PathBuf>;
    link(root.join("elsewhere"), target.join("linked")).unwrap();
    link(root.join("elsewhere/debug"), target.join("plain/debug")).unwrap();
    assert_eq!(
        nested_targets(&target),
        ["fingerprinted", "tagged", "untagged"].map(|name| target.join(name))
    );
}

/// A tree like `tree`, whose binary prints what its workspace library crate
/// `shared` (same name and version in every tree) says.
pub(crate) fn shared_tree(dir: &Path, says: &str) {
    tree(dir, "unused", None);
    fs::create_dir_all(dir.join("shared/src")).unwrap();
    fs::write(
        dir.join("shared/Cargo.toml"),
        "[package]\nname = \"shared\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("shared/src/lib.rs"),
        format!("pub fn says() -> &'static str {{ \"{says}\" }}\n"),
    )
    .unwrap();
    let manifest = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!("{manifest}\n[dependencies]\nshared = {{ path = \"shared\" }}\n\n[workspace]\n"),
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        "fn main() { println!(\"{}\", shared::says()); }\n",
    )
    .unwrap();
    let lock = crate::testing::toolchain_command("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(dir)
        .envs(env())
        .output()
        .unwrap();
    assert!(lock.status.success());
}

/// t-1259: two trees whose shared library crate differs, built in turn in one
/// slot directory and in a build directory under it; the binary of each links
/// its own tree's library, whichever tree's artifacts are newer.
#[test]
fn two_trees_with_a_differing_shared_crate_each_link_their_own() {
    let root = scratch("shared-crate");
    let (a, b, target) = (root.join("a"), root.join("b"), root.join("target"));
    let nested = target.join("yard-live");
    shared_tree(&b, "A");
    shared_tree(&a, "B");
    age(&a.join("shared/src/lib.rs"));
    age(&a.join("src/main.rs"));
    build(&b, &target);
    assert_eq!(run(&b, &nested), "A");
    let (prepared, said) = build(&a, &target);
    assert!(matches!(prepared, Prepared::Cleaned(_)), "{prepared:?}");
    assert_eq!(said, "B", "a linked b's shared crate");
    assert_eq!(
        run(&a, &nested),
        "B",
        "a linked b's shared crate under the target"
    );
    age(&b.join("shared/src/lib.rs"));
    age(&b.join("src/main.rs"));
    assert_eq!(build(&b, &target).1, "A");
    assert_eq!(run(&b, &nested), "A");
}

/// t-1438: manifests under a workspace that are not among its members, which
/// cargo refuses ("believes it's in a workspace when it's not"), hold nothing
/// the slot's directory can have been built from: each is passed over, the
/// workspace is still cleaned and its dependency stays built.
#[test]
fn a_stray_non_member_manifest_does_not_make_the_build_cold() {
    let root = scratch("stray-manifest");
    let (one, lib, target) = (root.join("one"), root.join("dep"), root.join("target"));
    dep(&lib);
    tree(&one, "one", Some(&lib));
    let manifest = fs::read_to_string(one.join("Cargo.toml")).unwrap();
    fs::write(one.join("Cargo.toml"), format!("{manifest}\n[workspace]\n")).unwrap();
    assert_eq!(build(&one, &target).0, Prepared::Fresh);
    let dep_built = rlibs(&target);
    assert_eq!(dep_built.len(), 1);
    for name in ["stray", "deeper/probe"] {
        let stray = one.join("research").join(name);
        let package = stray.file_name().unwrap().to_string_lossy().into_owned();
        fs::create_dir_all(stray.join("src")).unwrap();
        fs::write(
            stray.join("Cargo.toml"),
            format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        )
        .unwrap();
        fs::write(stray.join("src/lib.rs"), "").unwrap();
    }
    let (prepared, _) = build(&one, &target);
    assert_eq!(prepared, Prepared::Cleaned(vec!["same@0.1.0".to_string()]));
    assert_eq!(rlibs(&target), dep_built, "the dependency was rebuilt");
}

/// t-1457: a second workspace under the worktree whose dependencies cargo
/// cannot resolve offline (`cargo metadata --no-deps` reads it, `cargo clean`
/// does not) leaves the main workspace's dependencies built.
#[test]
fn a_second_workspace_unresolvable_offline_does_not_make_the_build_cold() {
    let root = scratch("unresolvable");
    let (one, lib, target) = (root.join("one"), root.join("dep"), root.join("target"));
    dep(&lib);
    tree(&one, "one", Some(&lib));
    assert_eq!(build(&one, &target).0, Prepared::Fresh);
    let dep_built = rlibs(&target);
    let other = one.join("research");
    fs::create_dir_all(other.join("src")).unwrap();
    fs::write(
        other.join("Cargo.toml"),
        "[package]\nname = \"research\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
         [dependencies]\nyard-no-such-crate = \"1\"\n\n[workspace]\n",
    )
    .unwrap();
    fs::write(other.join("src/lib.rs"), "").unwrap();
    let (prepared, _) = build(&one, &target);
    assert!(matches!(prepared, Prepared::Cleaned(_)), "{prepared:?}");
    assert_eq!(rlibs(&target), dep_built, "the dependency was rebuilt");
}

/// t-1526: the same tree at a second path, built into the same target
/// directory, runs a binary compiled at its own path.
#[test]
fn the_same_tree_at_another_path_is_built_at_that_path() {
    let root = scratch("other-path");
    let (one, two, target) = (root.join("one"), root.join("two"), root.join("target"));
    for dir in [&one, &two] {
        tree(dir, "", None);
        let main = dir.join("src/main.rs");
        fs::write(
            &main,
            "fn main() { println!(\"{}\", env!(\"CARGO_MANIFEST_DIR\")); }\n",
        )
        .unwrap();
        age(&main);
    }
    let at = |dir: &Path| dir.canonicalize().unwrap().display().to_string();
    assert_eq!(build(&one, &target).1, at(&one));
    let (prepared, said) = build(&two, &target);
    assert_eq!(said, at(&two), "prepared: {prepared:?}");
}

/// t-1526: another path cleans the workspace's crates and leaves third-party
/// ones built; a record naming only a tree, the old format, cleans too.
#[test]
fn another_path_or_an_old_record_cleans_and_dependencies_stay_built() {
    let root = scratch("old-record");
    let (one, two) = (root.join("one"), root.join("two"));
    let (lib, target) = (root.join("dep"), root.join("target"));
    dep(&lib);
    tree(&one, "same", Some(&lib));
    tree(&two, "same", Some(&lib));
    let cleaned = Prepared::Cleaned(vec!["same@0.1.0".to_string()]);
    assert_eq!(build(&one, &target).0, Prepared::Fresh);
    let dep_built = rlibs(&target);
    assert_eq!(build(&two, &target).0, cleaned);
    assert_eq!(build(&two, &target).0, Prepared::Same);
    let record = fs::read_to_string(target.join(RECORD)).unwrap();
    let tree_only = format!("{}\n", record.lines().next().unwrap());
    fs::write(target.join(RECORD), tree_only).unwrap();
    assert_eq!(build(&two, &target).0, cleaned);
    assert_eq!(rlibs(&target), dep_built, "the dependency was rebuilt");
}
