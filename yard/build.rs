//! Lists `src/store/migrations/*.sql` in name order for the store to include,
//! so adding a migration is adding a file and no shared line.

#[path = "src/testing/build_env_allow.rs"]
mod build_env_allow;

use std::error::Error;
use std::fmt::Write;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    // Read at run time, not with `env!`: build slots share one target dir, so
    // this script, once compiled, runs for every checkout that builds there,
    // and cargo sets `CARGO_MANIFEST_DIR` to the one building now.
    let manifest = std::env::var("CARGO_MANIFEST_DIR")?;
    let dir = Path::new(&manifest).join("src/store/migrations");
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
    host_build_env();
    stamp_build(Path::new(&manifest));
    Ok(())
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
