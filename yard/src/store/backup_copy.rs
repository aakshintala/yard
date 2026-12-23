//! The copies of the store in `[service] backup_dir` (contracts.md, the
//! store): each is written by `VACUUM INTO` under a `.partial` name, then
//! gzipped to `<name>.db.gz.partial`, renamed once whole, and the
//! uncompressed file deleted. Copies from before the gzip stay `<name>.db`
//! and are read and pruned by the same rules.
//!
//! Holds: Copy names, gzip and gunzip, a copy's schema; the `backup_pushed`
//! events.
//!
//! Edit it for: A copy's format or name; what a push records.

use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::types::Timestamp;

use super::StoreError;

/// How many copies taken before a migration (`yard-before-*`) are kept,
/// apart from the hourly ones.
pub const PRE_MIGRATION_KEEP: usize = 3;

/// `name` without its copy suffix, `.db.gz` or `.db`; `None` for any other
/// name, a `.partial` one included.
pub fn copy_stem(name: &str) -> Option<&str> {
    name.strip_suffix(".db.gz")
        .or_else(|| name.strip_suffix(".db"))
}

/// The ms in the name of an hourly copy, `yard-<ms>.db.gz` or
/// `yard-<ms>.db`; `None` for any other name.
pub fn hourly_copy_time(name: &str) -> Option<i64> {
    copy_stem(name)?.strip_prefix("yard-")?.parse().ok()
}

/// The time in the name of a copy taken before migrating,
/// `yard-before-<migration>-<UTC time>.db.gz` (or `.db`); `None` for any
/// other name, a `.partial` file included.
pub(crate) fn pre_migration_copy_time(name: &str) -> Option<Timestamp> {
    let rest = copy_stem(name)?.strip_prefix("yard-before-")?;
    super::commitments::parse_file_stamp(rest.rsplit_once('-')?.1)
}

/// Gzip the uncompressed copy at `partial` (`<dir>/<name>.db.partial`) to
/// `<dir>/<name>.db.gz`: written as `<name>.db.gz.partial`, renamed once
/// whole, then `partial` is deleted. On an error both partial files are
/// removed and the copy counts as not made. Returns the `.db.gz` path.
pub fn gzip_copy(partial: &Path) -> std::io::Result<PathBuf> {
    let name = partial
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".db.partial"))
        .ok_or_else(|| std::io::Error::other("a copy to gzip is named <name>.db.partial"))?;
    let target = partial.with_file_name(format!("{name}.db.gz"));
    let zipped = partial.with_file_name(format!("{name}.db.gz.partial"));
    let written = (|| {
        let mut input = BufReader::new(File::open(partial)?);
        let output = BufWriter::new(File::create(&zipped)?);
        let mut encoder = flate2::write::GzEncoder::new(output, flate2::Compression::default());
        std::io::copy(&mut input, &mut encoder)?;
        let mut output = encoder.finish()?;
        output.flush()?;
        output
            .into_inner()
            .map_err(|e| e.into_error())?
            .sync_all()?;
        std::fs::rename(&zipped, &target)
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&zipped);
        let _ = std::fs::remove_file(partial);
        return Err(error);
    }
    std::fs::remove_file(partial)?;
    Ok(target)
}

/// Gunzip `from` into a new file `to`: how a copy is restored.
pub fn gunzip_copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut input = flate2::read::GzDecoder::new(BufReader::new(File::open(from)?));
    let mut output = BufWriter::new(File::create_new(to)?);
    std::io::copy(&mut input, &mut output)?;
    output.flush()
}

/// The schema of the copy at `path`, as [`super::Store::schema`] says it. A
/// gzipped copy is unpacked beside itself for as long as the read takes,
/// under a name the next copy before a migration clears after a crash.
pub(crate) fn copy_schema(path: &Path) -> Result<String, String> {
    static READS: AtomicU64 = AtomicU64::new(0);
    let read = |path: &Path| {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
        rusqlite::Connection::open_with_flags(path, flags)
            .map_err(StoreError::from)
            .and_then(|conn| super::deploys::schema_of(&conn))
            .map_err(|error| error.to_string())
    };
    if path.extension().is_none_or(|extension| extension != "gz") {
        return read(path);
    }
    let unpacked = path.with_file_name(format!(
        "yard-before-read-{}-{}.partial",
        std::process::id(),
        READS.fetch_add(1, Ordering::Relaxed)
    ));
    let schema = gunzip_copy(path, &unpacked)
        .map_err(|error| error.to_string())
        .and_then(|()| read(&unpacked));
    let _ = std::fs::remove_file(&unpacked);
    schema
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gzipped_copy_reads_back_the_same_bytes_and_leaves_no_partial() {
        let dir = crate::testing::TempDir::new("backup-copy", "gzip");
        let partial = dir.path().join("yard-5.db.partial");
        let bytes: Vec<u8> = (0..100_000u32).map(|n| (n % 7) as u8).collect();
        std::fs::write(&partial, &bytes).unwrap();
        let target = gzip_copy(&partial).unwrap();
        assert_eq!(target, dir.path().join("yard-5.db.gz"));
        assert!(std::fs::metadata(&target).unwrap().len() < bytes.len() as u64 / 10);
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["yard-5.db.gz"]);
        let back = dir.path().join("back.db");
        gunzip_copy(&target, &back).unwrap();
        assert_eq!(std::fs::read(&back).unwrap(), bytes);
    }

    #[test]
    fn a_copy_that_fails_to_gzip_leaves_nothing() {
        let dir = crate::testing::TempDir::new("backup-copy", "gzip-fails");
        // A directory where the gzipped partial goes: the gzip fails.
        let partial = dir.path().join("yard-5.db.partial");
        std::fs::write(&partial, b"bytes").unwrap();
        std::fs::create_dir(dir.path().join("yard-5.db.gz.partial")).unwrap();
        assert!(gzip_copy(&partial).is_err());
        assert!(!partial.exists());
        assert!(!dir.path().join("yard-5.db.gz").exists());
    }

    #[test]
    fn copy_names_read_with_or_without_gzip() {
        assert_eq!(hourly_copy_time("yard-12.db.gz"), Some(12));
        assert_eq!(hourly_copy_time("yard-12.db"), Some(12));
        assert_eq!(hourly_copy_time("yard-12.db.gz.partial"), None);
        assert_eq!(
            hourly_copy_time("yard-before-x-20261203T120000Z.db.gz"),
            None
        );
        let at = pre_migration_copy_time("yard-before-x-20261203T120000Z.db.gz");
        assert_eq!(
            at,
            pre_migration_copy_time("yard-before-x-20261203T120000Z.db")
        );
        assert!(at.is_some());
        assert_eq!(
            pre_migration_copy_time("yard-before-x-20261203T120000Z.db.gz.partial"),
            None
        );
    }
}
