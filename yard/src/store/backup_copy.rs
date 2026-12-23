//! The copies of the store in `[service] backup_dir` (contracts.md, the
//! store): each is written by `VACUUM INTO` under a `.partial` name, then
//! compressed with zstd to `<name>.db.zst.partial`, read back whole, renamed,
//! and the uncompressed file deleted. Copies from before zstd stay
//! `<name>.db.gz`, or `<name>.db` from before compression, and are read and
//! pruned by the same rules.
//!
//! Holds: Copy names, compressing and unpacking, a copy's schema; the
//! `backup_pushed` events.
//!
//! Edit it for: A copy's format or name; what a push records.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::types::Timestamp;

use super::StoreError;

/// How many copies taken before a migration (`yard-before-*`) are kept,
/// apart from the hourly ones.
pub const PRE_MIGRATION_KEEP: usize = 3;

/// The endings of a copy's name, newest format first.
pub const COPY_SUFFIXES: [&str; 3] = [".db.zst", ".db.gz", ".db"];

/// zstd's level for a copy.
const LEVEL: i32 = 9;
/// How far back a match may reach: 128 MB, the widest window `zstd -d`
/// opens with no flag.
const WINDOW_LOG: u32 = 27;
/// zstd's worker threads for one copy.
const THREADS: u32 = 2;

/// `name` without its copy suffix, one of [`COPY_SUFFIXES`]; `None` for any
/// other name, a `.partial` one included.
pub fn copy_stem(name: &str) -> Option<&str> {
    COPY_SUFFIXES
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
}

/// The ms in the name of an hourly copy, `yard-<ms>` and a copy suffix;
/// `None` for any other name.
pub fn hourly_copy_time(name: &str) -> Option<i64> {
    copy_stem(name)?.strip_prefix("yard-")?.parse().ok()
}

/// The time in the name of a copy taken before migrating,
/// `yard-before-<migration>-<UTC time>` and a copy suffix; `None` for any
/// other name, a `.partial` file included.
pub(crate) fn pre_migration_copy_time(name: &str) -> Option<Timestamp> {
    let rest = copy_stem(name)?.strip_prefix("yard-before-")?;
    super::commitments::parse_file_stamp(rest.rsplit_once('-')?.1)
}

/// Compress the uncompressed copy at `partial` (`<dir>/<name>.db.partial`)
/// to `<dir>/<name>.db.zst`: written as `<name>.db.zst.partial` with zstd's
/// checksum, read back whole, renamed once its size matches, then `partial`
/// is deleted. On an error both partial files are removed and the copy
/// counts as not made. Returns the `.db.zst` path.
pub fn compress_copy(partial: &Path) -> std::io::Result<PathBuf> {
    compress_copy_with(partial, write_zstd)
}

/// [`compress_copy`], with `write` putting the `u64` bytes of the open copy
/// at the compressed partial's path: a test's `write` can damage them.
fn compress_copy_with(
    partial: &Path,
    write: impl FnOnce(BufReader<File>, u64, &Path) -> std::io::Result<()>,
) -> std::io::Result<PathBuf> {
    let name = partial
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".db.partial"))
        .ok_or_else(|| std::io::Error::other("a copy to compress is named <name>.db.partial"))?;
    let target = partial.with_file_name(format!("{name}.db.zst"));
    let packed = partial.with_file_name(format!("{name}.db.zst.partial"));
    let written = (|| {
        let input = File::open(partial)?;
        let size = input.metadata()?.len();
        write(BufReader::new(input), size, &packed)?;
        check_whole(&packed, size)?;
        std::fs::rename(&packed, &target)
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&packed);
        let _ = std::fs::remove_file(partial);
        return Err(error);
    }
    std::fs::remove_file(partial)?;
    Ok(target)
}

/// Write the `size` bytes of `input` as one zstd frame at `to`, synced.
fn write_zstd(mut input: impl Read, size: u64, to: &Path) -> std::io::Result<()> {
    let output = BufWriter::new(File::create(to)?);
    let mut encoder = zstd::stream::write::Encoder::new(output, LEVEL)?;
    encoder.include_checksum(true)?;
    encoder.long_distance_matching(true)?;
    encoder.window_log(WINDOW_LOG)?;
    encoder.multithread(THREADS)?;
    encoder.set_pledged_src_size(Some(size))?;
    std::io::copy(&mut input, &mut encoder)?;
    let mut output = encoder.finish()?;
    output.flush()?;
    output.into_inner().map_err(|e| e.into_error())?.sync_all()
}

/// Unpack the compressed copy at `path` to nowhere: an error unless it reads
/// to its end, its checksum holding, and is `size` bytes long.
fn check_whole(path: &Path, size: u64) -> std::io::Result<()> {
    let read = std::io::copy(&mut copy_reader(path)?, &mut std::io::sink())?;
    if read != size {
        return Err(std::io::Error::other(format!(
            "the compressed copy reads back as {read} bytes, not {size}"
        )));
    }
    Ok(())
}

/// Whether the copy at `path` is compressed, going by its ending.
pub fn is_compressed(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "zst" || extension == "gz")
}

/// The store's bytes in the compressed copy at `path`, `.db.zst` or
/// `.db.gz`. A cut-off or corrupted copy errs while it is read.
pub fn copy_reader(path: &Path) -> std::io::Result<Box<dyn Read>> {
    let input = BufReader::new(File::open(path)?);
    Ok(match path.extension() {
        Some(extension) if extension == "gz" => Box::new(flate2::read::GzDecoder::new(input)),
        _ => Box::new(zstd::stream::read::Decoder::with_buffer(input)?),
    })
}

/// Unpack the compressed copy `from` into a new file `to`: how a copy is
/// restored.
pub fn unpack_copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut input = copy_reader(from)?;
    let mut output = BufWriter::new(File::create_new(to)?);
    std::io::copy(&mut input, &mut output)?;
    output.flush()
}

/// Gzip `<dir>/<name>.db.partial` to `<dir>/<name>.db.gz` and delete it: a
/// copy as builds before zstd left it, for tests.
#[cfg(test)]
pub(crate) fn gzip_copy(partial: &Path) -> std::io::Result<PathBuf> {
    let target = partial.with_extension("gz");
    let mut encoder =
        flate2::write::GzEncoder::new(File::create(&target)?, flate2::Compression::default());
    std::io::copy(&mut File::open(partial)?, &mut encoder)?;
    encoder.finish()?;
    std::fs::remove_file(partial)?;
    Ok(target)
}

/// The schema of the copy at `path`, as [`super::Store::schema`] says it. A
/// compressed copy is unpacked beside itself for as long as the read takes,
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
    if !is_compressed(path) {
        return read(path);
    }
    let unpacked = path.with_file_name(format!(
        "yard-before-read-{}-{}.partial",
        std::process::id(),
        READS.fetch_add(1, Ordering::Relaxed)
    ));
    let schema = unpack_copy(path, &unpacked)
        .map_err(|error| error.to_string())
        .and_then(|()| read(&unpacked));
    let _ = std::fs::remove_file(&unpacked);
    schema
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Bytes that compress, but not to nearly nothing: 400 KB of a
    /// linear congruential sequence's high bits, twice.
    fn bytes() -> Vec<u8> {
        let mut state = 1u32;
        let once: Vec<u8> = (0..400_000)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 26) as u8
            })
            .collect();
        once.repeat(2)
    }

    /// A compressed copy of [`bytes`] in `dir`.
    fn compressed(dir: &Path) -> PathBuf {
        let partial = dir.join("yard-5.db.partial");
        std::fs::write(&partial, bytes()).unwrap();
        compress_copy(&partial).unwrap()
    }

    #[test]
    fn a_compressed_copy_reads_back_the_same_bytes_and_leaves_no_partial() {
        let dir = TempDir::new("backup-copy", "zstd");
        let target = compressed(dir.path());
        assert_eq!(target, dir.path().join("yard-5.db.zst"));
        // The second half is a repeat of the first: one copy's worth is left.
        assert!(std::fs::metadata(&target).unwrap().len() < 400_000);
        assert_eq!(names(dir.path()), ["yard-5.db.zst"]);
        let back = dir.path().join("back.db");
        unpack_copy(&target, &back).unwrap();
        assert_eq!(std::fs::read(&back).unwrap(), bytes());
    }

    #[test]
    fn a_frame_carries_a_checksum() {
        let dir = TempDir::new("backup-copy", "frame");
        let frame = std::fs::read(compressed(dir.path())).unwrap();
        assert_eq!(frame[..4], [0x28, 0xb5, 0x2f, 0xfd]);
        assert_ne!(frame[4] & 0b100, 0, "the content checksum flag");
    }

    /// The window a zstd frame asks its reader for (RFC 8878, 3.1.1.1).
    fn window_of(frame: &[u8]) -> u64 {
        let descriptor = frame[4];
        assert_eq!(descriptor & 0b10_0000, 0, "no window: one segment");
        let base = 1u64 << (10 + (frame[5] >> 3));
        base + base / 8 * u64::from(frame[5] & 0b111)
    }

    #[test]
    fn a_copy_larger_than_the_window_opens_within_128_mb() {
        let dir = TempDir::new("backup-copy", "window");
        let packed = dir.path().join("yard-5.db.zst.partial");
        // zstd narrows the window to a smaller input, so only an input over
        // 128 MB shows the one set.
        let size = (128 << 20) + (1 << 20);
        write_zstd(std::io::repeat(7).take(size), size, &packed).unwrap();
        assert_eq!(window_of(&std::fs::read(&packed).unwrap()), 128 << 20);
        // `zstd -d` with no flag refuses a window over 2^27 bytes.
        let mut decoder = zstd::stream::read::Decoder::new(File::open(&packed).unwrap()).unwrap();
        decoder.window_log_max(27).unwrap();
        let read = std::io::copy(&mut decoder, &mut std::io::sink()).unwrap();
        assert_eq!(read, size);
    }

    #[test]
    fn a_cut_off_or_corrupted_copy_is_refused() {
        let dir = TempDir::new("backup-copy", "damaged");
        let target = compressed(dir.path());
        let whole = std::fs::read(&target).unwrap();
        let mut flipped = whole.clone();
        flipped[whole.len() / 2] ^= 0xff;
        let mut checksum = whole.clone();
        *checksum.last_mut().unwrap() ^= 0xff;
        let damaged = [
            &whole[..whole.len() / 2],
            &whole[..whole.len() - 1],
            &flipped,
            &checksum,
        ];
        for (at, bytes_left) in damaged.into_iter().enumerate() {
            std::fs::write(&target, bytes_left).unwrap();
            let back = dir.path().join(format!("back-{at}.db"));
            assert!(unpack_copy(&target, &back).is_err(), "damage {at}");
            assert!(
                check_whole(&target, bytes().len() as u64).is_err(),
                "damage {at}"
            );
        }
        std::fs::write(&target, &whole).unwrap();
        assert!(check_whole(&target, bytes().len() as u64).is_ok());
        assert!(check_whole(&target, bytes().len() as u64 + 1).is_err());
    }

    #[test]
    fn a_copy_damaged_while_written_is_not_published_and_leaves_nothing() {
        type Damage = fn(&mut Vec<u8>);
        let damages: [(&str, Damage); 3] = [
            ("cut off", |frame| frame.truncate(frame.len() / 2)),
            ("corrupted", |frame| {
                let middle = frame.len() / 2;
                frame[middle] ^= 0xff;
            }),
            ("whole, but of fewer bytes", |frame| {
                *frame = zstd::encode_all(&b"short"[..], LEVEL).unwrap();
            }),
        ];
        for (what, damage) in damages {
            let dir = TempDir::new("backup-copy", "damaged-write");
            let partial = dir.path().join("yard-5.db.partial");
            std::fs::write(&partial, bytes()).unwrap();
            let made = compress_copy_with(&partial, |input, size, to| {
                write_zstd(input, size, to)?;
                let mut frame = std::fs::read(to)?;
                damage(&mut frame);
                std::fs::write(to, frame)
            });
            assert!(made.is_err(), "{what}");
            assert!(names(dir.path()).is_empty(), "{what}");
        }
    }

    #[test]
    fn a_copy_that_fails_to_compress_leaves_nothing() {
        let dir = TempDir::new("backup-copy", "compress-fails");
        // A directory where the compressed partial goes: the write fails.
        let partial = dir.path().join("yard-5.db.partial");
        std::fs::write(&partial, b"bytes").unwrap();
        std::fs::create_dir(dir.path().join("yard-5.db.zst.partial")).unwrap();
        assert!(compress_copy(&partial).is_err());
        assert!(!partial.exists());
        assert!(!dir.path().join("yard-5.db.zst").exists());
    }

    #[test]
    fn copy_names_read_with_every_ending() {
        for suffix in COPY_SUFFIXES {
            assert_eq!(hourly_copy_time(&format!("yard-12{suffix}")), Some(12));
            assert_eq!(hourly_copy_time(&format!("yard-12{suffix}.partial")), None);
            let before = format!("yard-before-x-20261203T120000Z{suffix}");
            assert_eq!(hourly_copy_time(&before), None);
            assert_eq!(
                pre_migration_copy_time(&before),
                pre_migration_copy_time("yard-before-x-20261203T120000Z.db")
            );
            assert!(pre_migration_copy_time(&before).is_some());
            assert_eq!(pre_migration_copy_time(&format!("{before}.partial")), None);
        }
    }
}
