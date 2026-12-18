//! Lists `src/store/migrations/*.sql` in name order for the store to include,
//! so adding a migration is adding a file and no shared line. Sets
//! `YARD_VERSION`, the version `yardd` and a worker compare: the package
//! version and the commit built, so two builds of different commits differ.
//!
//! Edit it for: Nothing: there is no list to edit (see the Migrations section
//! of `docs/contracts.md`).

#[path = "src/testing/build_env_allow.rs"]
mod build_env_allow;

use std::error::Error;
use std::fmt::Write;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    // Read at run time, not with `env!`: build slots share one target dir, so
    // this script, once compiled, runs for every checkout that builds there,
    // and cargo sets `CARGO_MANIFEST_DIR` to the one building now.
    let manifest = std::env::var("CARGO_MANIFEST_DIR")?;
    let dir = Path::new(&manifest).join("src/store/migrations");
    version(Path::new(&manifest));
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let file = entry?.file_name();
        let file = file
            .to_str()
            .ok_or_else(|| format!("migration file name {file:?} is not UTF-8"))?;
        if let Some(name) = file.strip_suffix(".sql") {
            names.push(name.to_string());
        }
    }
    names.sort();
    let mut out = String::from("&[\n");
    for name in &names {
        if !well_named(name) {
            return Err(format!("migration {name}.sql: name it <YYYYMMDDHHMM>_t<N>_<slug>.sql").into());
        }
        let path = dir.join(format!("{name}.sql"));
        writeln!(
            out,
            "    ({name:?}, include_str!({:?})),",
            path.display().to_string()
        )?;
    }
    out.push(']');
    let target = Path::new(&std::env::var("OUT_DIR")?).join("migrations.rs");
    std::fs::write(target, out)?;
    host_build_env();
    stamp_build(Path::new(&manifest));
    Ok(())
}

/// `YARD_VERSION`: `<package version>+<12 hex>`, where the 12 hex are the
/// start of the commit built, or, when the source is not a git checkout or
/// `git` is not on `PATH`, of a hash of the source files, so two builds of
/// different sources differ in either case. Rebuilt when HEAD, the branch it
/// names, or the sources move.
fn version(manifest: &Path) {
    let version = Version::of(manifest);
    for path in &version.watch {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    println!("cargo:rustc-env=YARD_VERSION={}", version.text);
}

/// The version string, and what to watch to rebuild it when it changes.
#[derive(Debug)]
pub struct Version {
    pub text: String,
    pub watch: Vec<PathBuf>,
}

/// The files and directories the source hash reads, under the package.
const SOURCES: [&str; 8] = [
    "src",
    // The path dependency `harness` is built into yardd and a worker, so a
    // change there is a change of the build.
    "harness",
    "console",
    "deploy",
    "briefs",
    "build.rs",
    "Cargo.toml",
    "Cargo.lock",
];

/// The variables that choose which repository `git` works on (`git rev-parse
/// --local-env-vars`, less the config ones).
const REPOSITORY_SELECTORS: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_GRAFT_FILE",
];

impl Version {
    /// The version of the package in `dir`.
    pub fn of(dir: &Path) -> Version {
        // Read when the script runs; a script compiled by cargo also has it
        // from its compile. `env!` would refuse a script compiled without
        // cargo (tests/build_script.rs).
        let package = std::env::var("CARGO_PKG_VERSION")
            .ok()
            .or_else(|| option_env!("CARGO_PKG_VERSION").map(String::from))
            .unwrap_or_else(|| "0.0.0".into());
        let git = |args: &[&str]| {
            let mut command = std::process::Command::new("git");
            // `-C` does not override these: a build run from a git hook has
            // them set to the repository being committed to, not this one.
            for name in REPOSITORY_SELECTORS {
                command.env_remove(name);
            }
            let out = command.arg("-C").arg(dir).args(args).output().ok()?;
            let text = String::from_utf8(out.stdout).ok()?;
            (out.status.success() && !text.trim().is_empty()).then(|| text.trim().to_string())
        };
        let Some(commit) = git(&["rev-parse", "--short=12", "HEAD"]) else {
            return Version {
                text: format!("{package}+{}", source_hash(dir)),
                watch: SOURCES.iter().map(|name| dir.join(name)).collect(),
            };
        };
        let git_path = |name: &str| Some(dir.join(git(&["rev-parse", "--git-path", name])?));
        let mut watch = Vec::new();
        // `HEAD` always exists. `packed-refs` is made by `git gc`, which
        // moves refs into it without moving the commit, so one that does
        // not exist is not watched: a path that does not exist would rerun
        // this script on every build.
        watch.extend(git_path("HEAD"));
        watch.extend(git_path("packed-refs").filter(|path| path.exists()));
        if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]).and_then(|name| git_path(&name))
        {
            // A branch whose ref is packed has no file of its own until it
            // moves, and moving it changes neither `HEAD` nor `packed-refs`.
            // The nearest directory that exists sees the file made.
            let mut path = branch;
            while !path.exists() && path.pop() {}
            watch.push(path);
        }
        Version {
            text: format!("{package}+{commit}"),
            watch,
        }
    }
}

/// The first 12 hex digits of an FNV-1a hash of the names and bytes of the
/// files under [`SOURCES`], in name order.
fn source_hash(dir: &Path) -> String {
    fn files(path: &Path, into: &mut Vec<PathBuf>) {
        match std::fs::read_dir(path) {
            Ok(entries) => entries
                .flatten()
                .for_each(|entry| files(&entry.path(), into)),
            Err(_) if path.is_file() => into.push(path.to_path_buf()),
            Err(_) => {}
        }
    }
    let mut all = Vec::new();
    for name in SOURCES {
        files(&dir.join(name), &mut all);
    }
    all.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for path in all {
        let name = path.strip_prefix(dir).unwrap_or(&path);
        feed(name.to_string_lossy().as_bytes());
        feed(&std::fs::read(&path).unwrap_or_default());
    }
    format!("{hash:016x}")[..12].to_string()
}

/// Stamps the binary with its commit as `YARD_BUILD`, the first 12 hex
/// characters, which `yard deploy pick` compares with main's commits to say
/// a pick is a rollback. A `YARD_BUILD` already in the environment wins; a
/// build outside a git checkout is not stamped.
fn stamp_build(manifest: &Path) {
    println!("cargo:rerun-if-env-changed=YARD_BUILD");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(manifest)
            .output()
            .ok()
            .filter(|out| out.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    // A new commit moves the branch's ref, not HEAD: watch both.
    if let Some(head) = git(&["rev-parse", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
    }
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(path) = git(&["rev-parse", "--git-path", &branch])
    {
        println!("cargo:rerun-if-changed={path}");
    }
    let from_env = std::env::var("YARD_BUILD").ok().filter(|b| !b.is_empty());
    let Some(build) = from_env.or_else(|| git(&["rev-parse", "--short=12", "HEAD"])) else {
        return;
    };
    println!("cargo:rustc-env=YARD_BUILD={build}");
}

/// Hands the tests the host's cargo and toolchain settings as they are now,
/// as `YARD_BUILD_ENV`, so the `yard` binary a test builds gets the settings
/// the tests were built with, not whatever the process holds by then. The rule
/// is `src/testing/build_env_allow.rs`; the ones cargo sets for a build script
/// itself are not the host's.
fn host_build_env() {
    let names = [
        "RUSTFLAGS",
        "RUSTDOCFLAGS",
        "SDKROOT",
        "DEVELOPER_DIR",
        "MACOSX_DEPLOYMENT_TARGET",
        "CARGO_TARGET_DIR",
    ];
    let mut pairs = Vec::new();
    let mut seen: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    for (name, value) in std::env::vars_os() {
        let (Some(name), Some(value)) = (name.to_str(), value.to_str()) else {
            continue;
        };
        let cargo_sets = name.starts_with("CARGO_ENCODED_")
            || ["RUSTC_LINKER", "RUSTC_WORKSPACE_WRAPPER"].contains(&name);
        if build_env_allow::passes(name) && !cargo_sets && !value.contains(['\n', '\x1f']) {
            pairs.push(format!("{name}={value}"));
            seen.push(name.to_string());
        }
    }
    // The ones set now, and the usual ones: a change or a new one rebuilds.
    for name in seen {
        println!("cargo:rerun-if-env-changed={name}");
    }
    pairs.sort();
    println!("cargo:rustc-env=YARD_BUILD_ENV={}", pairs.join("\x1f"));
}

/// `<digits>_<slug>`: twelve digits (UTC date and time), or four for the
/// files from before that rule. The slug is lowercase letters, digits and `_`.
fn well_named(name: &str) -> bool {
    let Some((stamp, slug)) = name.split_once('_') else {
        return false;
    };
    matches!(stamp.len(), 4 | 12)
        && stamp.bytes().all(|b| b.is_ascii_digit())
        && !slug.is_empty()
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
