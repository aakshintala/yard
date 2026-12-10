//! Lists `src/store/migrations/*.sql` in name order for the store to include,
//! so adding a migration is adding a file and no shared line. Sets
//! `YARD_VERSION`, the version `yardd` and a worker compare: the package
//! version and the commit built, so two builds of different commits differ.

use std::error::Error;
use std::fmt::Write;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    version();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/store/migrations");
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
            return Err(format!("migration {name}.sql: name it <YYYYMMDDHHMM>_<slug>.sql").into());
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
    Ok(())
}

/// `YARD_VERSION`: `<package version>+<12 hex>`, where the 12 hex are the
/// start of the commit built, or, when the source is not a git checkout or
/// `git` is not on `PATH`, of a hash of the source files, so two builds of
/// different sources differ in either case. Rebuilt when HEAD, the branch it
/// names, or the sources move.
fn version() {
    let version = Version::of(Path::new(env!("CARGO_MANIFEST_DIR")));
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
const SOURCES: [&str; 7] = [
    "src",
    "console",
    "deploy",
    "briefs",
    "build.rs",
    "Cargo.toml",
    "Cargo.lock",
];

impl Version {
    /// The version of the package in `dir`.
    pub fn of(dir: &Path) -> Version {
        let package = env!("CARGO_PKG_VERSION");
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .ok()?;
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
