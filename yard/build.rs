//! Lists `src/store/migrations/*.sql` in name order for the store to include,
//! so adding a migration is adding a file and no shared line.

#[path = "src/testing/build_env_allow.rs"]
mod build_env_allow;

use std::error::Error;
use std::fmt::Write;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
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
    host_build_env();
    build_commit();
    Ok(())
}

/// The commit the binary is built from, its first 8 hex characters, as
/// `YARD_BUILD`: what a worker names in its `register` and `yardd` in a
/// refusal (docs/design/worker.md, section 2). `YARD_BUILD` set in the
/// environment wins; with no git or no repository it is `unknown`. A new
/// commit, or a checkout of another, builds again.
fn build_commit() {
    println!("cargo:rerun-if-env-changed=YARD_BUILD");
    let git = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .ok()?;
        let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (out.status.success() && !text.is_empty()).then_some(text)
    };
    let build = match std::env::var("YARD_BUILD") {
        Ok(build) if !build.trim().is_empty() => build.trim().to_string(),
        _ => git(&["rev-parse", "--short=8", "HEAD"]).unwrap_or_else(|| "unknown".to_string()),
    };
    // HEAD names the branch, or the commit when detached; the branch's ref
    // moves with each commit, loose or packed.
    let mut watched = vec!["HEAD".to_string(), "packed-refs".to_string()];
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watched.push(branch);
    }
    for name in watched {
        if let Some(path) = git(&["rev-parse", "--git-path", &name]) {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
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
