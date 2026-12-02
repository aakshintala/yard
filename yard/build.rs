//! Lists `src/store/migrations/*.sql` in name order for the store to include,
//! so adding a migration is adding a file and no shared line.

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
    Ok(())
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
