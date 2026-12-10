//! Lists `src/store/migrations/*.sql` in name order for the store to include,
//! so adding a migration is adding a file and no shared line. Sets
//! `YARD_VERSION`, the version `yardd` and a worker compare: the package
//! version and the commit built, so two builds of different commits differ.

use std::error::Error;
use std::fmt::Write;
use std::path::Path;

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

/// `YARD_VERSION`: `<package version>+<first 12 hex of HEAD>`, or the package
/// version alone when the source is not a git checkout. Rebuilt when HEAD or
/// the branch it names moves.
fn version() {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).output().ok()?;
        let text = String::from_utf8(out.stdout).ok()?;
        (out.status.success() && !text.trim().is_empty()).then(|| text.trim().to_string())
    };
    let package = env!("CARGO_PKG_VERSION");
    let version = match git(&["rev-parse", "--short=12", "HEAD"]) {
        Some(commit) => format!("{package}+{commit}"),
        None => package.to_string(),
    };
    let mut watched = vec!["HEAD".to_string(), "packed-refs".to_string()];
    watched.extend(git(&["symbolic-ref", "-q", "HEAD"]));
    for name in watched {
        // A path that does not exist would rerun this script on every build.
        let path = git(&["rev-parse", "--git-path", &name]);
        if let Some(path) = path.filter(|path| Path::new(path).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    println!("cargo:rustc-env=YARD_VERSION={version}");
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
