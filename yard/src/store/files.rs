//! Files on a post (`docs/design/console-api.md`, Amendment 2026-12-06
//! (12), ticket 43).
//!
//! The bytes are stored in `files/` beside the database, named by their
//! SHA-256, so the same bytes are stored once; a row holds the post, the
//! name kept for show, the kind, the size and the hash. An image and a PDF
//! are told by their leading bytes under any name; anything else must be
//! UTF-8 with no NUL byte, and its kind comes from the end of its name. An
//! upload waits for its post for an hour, then its row is dropped. Removing
//! keeps the row, marked, and the bytes; `yard file purge` deletes the
//! bytes no row uses. Nothing here runs or unpacks a file.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::json;

use super::pictures::{PictureType, dimensions, sha256_hex};
use super::{OWNER, Store, StoreError};

/// The most files a post may carry.
pub const FILES_PER_POST: usize = 10;
/// The longest name kept, in bytes.
pub const FILE_NAME_MAX: usize = 120;
/// How long an upload waits for its post, in milliseconds.
pub const UPLOAD_WAIT_MS: i64 = 60 * 60 * 1000;
/// The most bytes one chunk of a role's upload carries.
pub const CHUNK_MAX_BYTES: usize = 512 * 1024;
/// How often a file may write `file.blocked`, in milliseconds.
pub const BLOCKED_EVERY_MS: i64 = 60 * 1000;
/// The directory, inside `files/`, that holds a role's upload while its
/// chunks arrive. Its name is never a hash.
const UPLOADS: &str = ".uploads";

/// The audit action a file put on a post writes.
pub const FILE_ADDED: &str = "file.added";
/// The audit action a file removed writes.
pub const FILE_REMOVED: &str = "file.removed";
/// The audit action a load a file's policy blocked writes.
pub const FILE_BLOCKED: &str = "file.blocked";

/// The kind of a file: an image or a PDF from its leading bytes, a text
/// kind from the end of its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileKind {
    Png,
    Jpeg,
    Webp,
    Gif,
    Pdf,
    Html,
    Svg,
    Markdown,
    Csv,
    Json,
    Text,
    /// Bytes with an image signature but no valid image header (D-318-3):
    /// stored, and served only as a download. Never listed in
    /// `[console] file_kinds`, so it is always taken.
    Other,
}

impl FileKind {
    pub(crate) const ALL: [FileKind; 11] = [
        FileKind::Png,
        FileKind::Jpeg,
        FileKind::Webp,
        FileKind::Gif,
        FileKind::Pdf,
        FileKind::Html,
        FileKind::Svg,
        FileKind::Markdown,
        FileKind::Csv,
        FileKind::Json,
        FileKind::Text,
    ];

    /// The word `[console] file_kinds` and the reads use.
    pub(crate) fn word(self) -> &'static str {
        match self {
            FileKind::Png => "png",
            FileKind::Jpeg => "jpeg",
            FileKind::Webp => "webp",
            FileKind::Gif => "gif",
            FileKind::Pdf => "pdf",
            FileKind::Html => "html",
            FileKind::Svg => "svg",
            FileKind::Markdown => "markdown",
            FileKind::Csv => "csv",
            FileKind::Json => "json",
            FileKind::Text => "text",
            FileKind::Other => "other",
        }
    }

    pub(crate) fn from_word(word: &str) -> Option<FileKind> {
        FileKind::ALL
            .into_iter()
            .chain([FileKind::Other])
            .find(|kind| kind.word() == word)
    }

    /// The media type it is served with (Amendment D-318-1, part 3).
    pub(crate) fn mime(self) -> &'static str {
        match self {
            FileKind::Png => "image/png",
            FileKind::Jpeg => "image/jpeg",
            FileKind::Webp => "image/webp",
            FileKind::Gif => "image/gif",
            FileKind::Pdf => "application/pdf",
            FileKind::Other => "application/octet-stream",
            FileKind::Html => "text/html",
            FileKind::Svg => "image/svg+xml",
            FileKind::Markdown | FileKind::Csv | FileKind::Json | FileKind::Text => {
                "text/plain; charset=utf-8"
            }
        }
    }

    /// An image served `inline`: never an SVG, which is a text kind.
    pub(crate) fn is_image(self) -> bool {
        matches!(
            self,
            FileKind::Png | FileKind::Jpeg | FileKind::Webp | FileKind::Gif
        )
    }

    /// A text kind: served only in the viewer's frame.
    pub(crate) fn is_text(self) -> bool {
        !self.is_image() && !matches!(self, FileKind::Pdf | FileKind::Other)
    }
}

impl Serialize for FileKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.word())
    }
}

/// What an upload may be: `[console]`'s limits and the free space the disk
/// keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLimits {
    /// The largest file, in bytes.
    pub(crate) max_bytes: u64,
    /// The most `files/` may hold, in bytes.
    pub(crate) max_total: u64,
    /// The kinds taken.
    pub(crate) kinds: BTreeSet<FileKind>,
    /// The free bytes the disk keeps: an upload that would leave less is
    /// refused.
    pub(crate) floor_bytes: u64,
}

impl Default for FileLimits {
    fn default() -> FileLimits {
        FileLimits {
            max_bytes: 10 * 1_000_000,
            max_total: 5 * 1_000_000_000,
            kinds: FileKind::ALL.into_iter().collect(),
            floor_bytes: crate::values::constants::LANES_DISK_MIN_FREE_GB * 1_000_000_000,
        }
    }
}

/// A file as the reads show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileRow {
    pub(crate) id: i64,
    /// The post it is on; none while it waits for one.
    #[serde(skip)]
    pub(crate) post: Option<i64>,
    pub(crate) name: String,
    pub(crate) kind: FileKind,
    pub size: u64,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) removed: bool,
    /// Its bytes are not in `files/`.
    pub(crate) missing: bool,
    /// Its sender gave no name: `name` is one the client or `yardd` made.
    #[serde(skip)]
    pub(crate) unnamed: bool,
    #[serde(skip)]
    pub(crate) hash: String,
    /// Who uploaded it.
    #[serde(skip)]
    pub(crate) by: String,
    #[serde(skip)]
    pub(crate) at: i64,
}

/// One unused hash in `files/` and its size in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PurgeHash {
    pub(crate) hash: String,
    pub(crate) bytes: u64,
}

/// What `yard file purge` found, and whether it deleted it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Purge {
    pub(crate) hashes: Vec<PurgeHash>,
    pub(crate) bytes: u64,
    pub(crate) deleted: bool,
}

/// A part of a file, read by offset and length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePart {
    pub(crate) file: FileRow,
    pub(crate) bytes: Vec<u8>,
}

fn refused(code: &'static str, reason: impl Into<String>) -> StoreError {
    StoreError::File {
        code,
        reason: reason.into(),
    }
}

/// The name kept for show: what follows the last `/` or `\`, with control
/// characters dropped, trimmed, at most [`FILE_NAME_MAX`] bytes; `file`
/// when nothing is left.
pub fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let kept: String = base.chars().filter(|c| !c.is_control()).collect();
    let mut kept = kept.trim().to_string();
    if kept.len() > FILE_NAME_MAX {
        let mut end = FILE_NAME_MAX;
        while !kept.is_char_boundary(end) {
            end -= 1;
        }
        kept.truncate(end);
    }
    match kept.is_empty() || kept == "." || kept == ".." {
        true => "file".to_string(),
        false => kept,
    }
}

/// An image or PDF by its leading bytes. An image counts only when its
/// header also gives a size in pixels; an image signature with no such
/// header is [`FileKind::Other`], a download (D-318-3). A GIF signature that
/// is plain text without its trailer stays text.
fn sniff(bytes: &[u8]) -> Option<FileKind> {
    let kind = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        // The first chunk is IHDR, 13 bytes long.
        if bytes.get(8..12) != Some(&[0, 0, 0, 13]) {
            return Some(FileKind::Other);
        }
        FileKind::Png
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        FileKind::Jpeg
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        FileKind::Webp
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        // A GIF's header is ASCII: its trailer byte tells it from text.
        if bytes.last() != Some(&0x3b) {
            return match std::str::from_utf8(bytes) {
                Ok(text) if !text.contains('\0') => None,
                _ => Some(FileKind::Other),
            };
        }
        FileKind::Gif
    } else if bytes.starts_with(b"%PDF-") {
        return Some(FileKind::Pdf);
    } else {
        return None;
    };
    match image_size(kind, bytes) {
        Some((width, height)) if width > 0 && height > 0 => Some(kind),
        _ => Some(FileKind::Other),
    }
}

fn text_kind(name: &str) -> FileKind {
    let suffix = name
        .rsplit_once('.')
        .map(|(_, suffix)| suffix.to_ascii_lowercase());
    match suffix.as_deref() {
        Some("html" | "htm") => FileKind::Html,
        Some("svg") => FileKind::Svg,
        Some("md") => FileKind::Markdown,
        Some("csv") => FileKind::Csv,
        Some("json") => FileKind::Json,
        _ => FileKind::Text,
    }
}

/// The kind of `bytes` named `name`, or the refusal coded `kind`: an image
/// or PDF by its leading bytes under any name (an image signature with no
/// valid header is `other`, always taken); else UTF-8 text with no NUL,
/// its kind from the end of the name.
pub fn kind_of(
    name: &str,
    bytes: &[u8],
    kinds: &BTreeSet<FileKind>,
) -> Result<FileKind, StoreError> {
    let kind = match sniff(bytes) {
        Some(kind) => kind,
        None => {
            let text = std::str::from_utf8(bytes).map_err(|_| {
                refused(
                    "kind",
                    "the file is not a listed image or PDF, nor UTF-8 text",
                )
            })?;
            if text.contains('\0') {
                return Err(refused("kind", "the text holds a NUL byte"));
            }
            text_kind(name)
        }
    };
    match kind == FileKind::Other || kinds.contains(&kind) {
        true => Ok(kind),
        false => Err(refused(
            "kind",
            format!("{} files are not taken here", kind.word()),
        )),
    }
}

/// Width and height of an image from its own header.
fn image_size(kind: FileKind, bytes: &[u8]) -> Option<(u32, u32)> {
    let picture = match kind {
        FileKind::Png => PictureType::Png,
        FileKind::Jpeg => PictureType::Jpeg,
        FileKind::Webp => PictureType::Webp,
        FileKind::Gif => {
            let side = |at: usize| -> Option<u32> {
                Some(u32::from(u16::from_le_bytes(
                    bytes.get(at..at + 2)?.try_into().ok()?,
                )))
            };
            return Some((side(6)?, side(8)?));
        }
        _ => return None,
    };
    dimensions(picture, bytes)
}

fn too_large(size: u64, most: u64) -> StoreError {
    refused(
        "size",
        format!(
            "the file is {} KB; the most is {} KB",
            size.div_ceil(1000),
            most / 1000
        ),
    )
}

/// Whether `name` may act for the owner on a file: the owner, or yardd's
/// own uid at its terminal.
fn owns_all(name: &str) -> bool {
    name == OWNER || name == "admin"
}

fn is_hash(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The hashes `files/` holds, with their sizes.
fn stored(dir: &Path) -> Result<BTreeMap<String, u64>, StoreError> {
    let mut hashes = BTreeMap::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(hashes),
        Err(error) => return Err(io(dir, error)),
    };
    for entry in entries {
        let entry = entry.map_err(|error| io(dir, error))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_hash(&name) {
            let size = match entry.metadata() {
                Ok(metadata) => metadata.len(),
                // Purged since the listing.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io(dir, error)),
            };
            hashes.insert(name, size);
        }
    }
    Ok(hashes)
}

fn io(path: &Path, error: std::io::Error) -> StoreError {
    StoreError::Files(format!("{}: {error}", path.display()))
}

/// Make `to` hold what `from` holds: copy each hash `to` lacks and remove
/// each hash `from` no longer has (Amendment D-318-1, part 2). A `from` not
/// made yet holds nothing. A hash purged before it is copied is skipped.
pub fn sync_files(from: &Path, to: &Path) -> Result<(), StoreError> {
    let live = stored(from)?;
    if live.is_empty() && !to.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(to).map_err(|error| io(to, error))?;
    let copied = stored(to)?;
    for hash in live.keys().filter(|hash| !copied.contains_key(*hash)) {
        let partial = to.join(format!(".{hash}"));
        let source = from.join(hash);
        match std::fs::copy(&source, &partial) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !source.exists() => {
                continue;
            }
            Err(error) => return Err(io(&partial, error)),
        }
        std::fs::rename(&partial, to.join(hash)).map_err(|error| io(to, error))?;
    }
    for hash in copied.keys().filter(|hash| !live.contains_key(*hash)) {
        std::fs::remove_file(to.join(hash)).map_err(|error| io(to, error))?;
    }
    Ok(())
}

/// What `yard doctor` shows of `files/` beside `database`, read without
/// writing: the hashes a row that is not removed uses whose bytes are gone,
/// and the stored hashes no row uses, with their sizes. A database not
/// there yet, or not migrated to files, has neither.
pub fn files_report(database: &Path) -> Result<(Vec<String>, BTreeMap<String, u64>), StoreError> {
    let dir = database.parent().unwrap_or(Path::new(".")).join("files");
    let mut stored = stored(&dir)?;
    let used = used_hashes(database)?;
    let missing = used
        .iter()
        .filter(|hash| !stored.contains_key(*hash))
        .cloned()
        .collect();
    stored.retain(|hash, _| !used.contains(hash));
    Ok((missing, stored))
}

/// The hashes a row of `database` that is not removed uses, read without
/// writing. A database not migrated to files uses none.
pub fn used_hashes(database: &Path) -> Result<BTreeSet<String>, StoreError> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let conn = rusqlite::Connection::open_with_flags(database, flags)?;
    let has_files: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'files')",
        [],
        |row| row.get(0),
    )?;
    let used: BTreeSet<String> = match has_files {
        true => {
            let mut statement =
                conn.prepare("SELECT DISTINCT hash FROM files WHERE removed = 0")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        }
        false => BTreeSet::new(),
    };
    Ok(used)
}

const COLUMNS: &str = "id, post, name, kind, size, hash, width, height, by, at, removed, unnamed";

impl Store {
    /// `files/` beside the database. An in-memory store has none.
    pub fn files_dir(&self) -> Result<PathBuf, StoreError> {
        match self.conn.path() {
            Some(path) if !path.is_empty() => Ok(Path::new(path)
                .parent()
                .unwrap_or(Path::new("."))
                .join("files")),
            _ => Err(StoreError::Files(
                "an in-memory store keeps no files".into(),
            )),
        }
    }

    fn file_row(&self, row: &rusqlite::Row<'_>, dir: &Path) -> rusqlite::Result<FileRow> {
        let kind: String = row.get(3)?;
        let hash: String = row.get(5)?;
        Ok(FileRow {
            id: row.get(0)?,
            post: row.get(1)?,
            name: row.get(2)?,
            kind: FileKind::from_word(&kind).unwrap_or(FileKind::Text),
            size: row.get::<_, i64>(4)? as u64,
            missing: !dir.join(&hash).is_file(),
            hash,
            width: row.get(6)?,
            height: row.get(7)?,
            by: row.get(8)?,
            at: row.get(9)?,
            removed: row.get(10)?,
            unnamed: row.get(11)?,
        })
    }

    fn file_rows(
        &self,
        filter: &str,
        values: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<FileRow>, StoreError> {
        let dir = self.files_dir().unwrap_or_default();
        let mut statement = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM files {filter}"))?;
        let rows = statement.query_map(values, |row| self.file_row(row, &dir))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Drop each upload and each waiting row left more than an hour.
    pub(crate) fn sweep_uploads(&self) -> Result<(), StoreError> {
        let before = self.now().0 - UPLOAD_WAIT_MS;
        let old: Vec<i64> = {
            let mut statement = self
                .conn
                .prepare("SELECT id FROM file_uploads WHERE at < ?1")?;
            let rows = statement.query_map([before], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        if let Ok(dir) = self.files_dir() {
            for id in &old {
                let _ = std::fs::remove_file(dir.join(UPLOADS).join(id.to_string()));
            }
        }
        self.conn
            .execute("DELETE FROM file_uploads WHERE at < ?1", [before])?;
        self.conn
            .execute("DELETE FROM files WHERE post IS NULL AND at < ?1", [before])?;
        Ok(())
    }

    /// The bytes `files/` holds now: the figure [`Store::check_room`] counts against the total,
    /// and what the console's Settings reads as "space used" (console-api.md, Amendment 13).
    pub(crate) fn files_used_bytes(&self) -> Result<u64, StoreError> {
        Ok(stored(&self.files_dir()?)?.values().sum())
    }

    /// Whether `extra` more bytes fit: with what `files/` holds and what the
    /// open uploads declared, under the total; with what they have still to
    /// write, over the disk's floor. Refused, coded `size`. A chunked upload
    /// checks this before it writes, not only at its end. `own` is an open
    /// upload being finalized: its reservation is not counted twice. Call it
    /// inside the transaction that then writes, so a check and the write it
    /// allows are one step.
    fn check_room(
        &self,
        limits: &FileLimits,
        extra: u64,
        own: Option<i64>,
    ) -> Result<(), StoreError> {
        let dir = self.files_dir()?;
        let held = self.files_used_bytes()?;
        let mut declared = 0u64;
        let mut unwritten = 0u64;
        let mut statement = self.conn.prepare("SELECT id, size FROM file_uploads")?;
        let open =
            statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
        for open in open {
            let (id, size) = open?;
            if own == Some(id) {
                continue;
            }
            let written = std::fs::metadata(dir.join(UPLOADS).join(id.to_string()))
                .map_or(0, |meta| meta.len());
            declared += size as u64;
            unwritten += (size as u64).saturating_sub(written);
        }
        if held + declared + extra > limits.max_total {
            return Err(refused(
                "size",
                format!(
                    "files hold {} MB with {} MB uploading; this file would pass the most, {} MB",
                    held / 1_000_000,
                    declared / 1_000_000,
                    limits.max_total / 1_000_000
                ),
            ));
        }
        std::fs::create_dir_all(&dir).map_err(|error| io(&dir, error))?;
        #[cfg(not(test))]
        let free = crate::local_effects::free_bytes(&dir).unwrap_or(0);
        #[cfg(test)]
        let free = tests::free_bytes(&dir).unwrap_or(0);
        if free.saturating_sub(unwritten + extra) < limits.floor_bytes {
            return Err(refused(
                "size",
                format!(
                    "the disk has {} MB free; this file would take it under its floor of {} MB",
                    free / 1_000_000,
                    limits.floor_bytes / 1_000_000
                ),
            ));
        }
        Ok(())
    }

    /// Store `bytes` named `name` as an upload by `by`, waiting for its post.
    /// Refused, coded `kind` or `size`, for what `limits` does not take.
    pub fn add_file(
        &self,
        name: &str,
        bytes: &[u8],
        by: &str,
        limits: &FileLimits,
    ) -> Result<FileRow, StoreError> {
        self.store_file(name, bytes, by, limits, None)
    }

    /// [`Store::add_file`], for a file its sender gave no name, such as a
    /// pasted image: `name` is the client's, kept for show.
    pub(crate) fn add_unnamed_file(
        &self,
        name: &str,
        bytes: &[u8],
        by: &str,
        limits: &FileLimits,
    ) -> Result<FileRow, StoreError> {
        self.joined(|| {
            let mut row = self.add_file(name, bytes, by, limits)?;
            self.conn
                .execute("UPDATE files SET unnamed = 1 WHERE id = ?1", [row.id])?;
            row.unnamed = true;
            Ok(row)
        })
    }

    /// [`Store::add_file`], for the bytes of open upload `own` when it is
    /// being ended. One transaction: the room check, the bytes and the row
    /// are one step against other uploads and `yard file purge`.
    fn store_file(
        &self,
        name: &str,
        bytes: &[u8],
        by: &str,
        limits: &FileLimits,
        own: Option<i64>,
    ) -> Result<FileRow, StoreError> {
        let size = bytes.len() as u64;
        if size > limits.max_bytes {
            return Err(too_large(size, limits.max_bytes));
        }
        let name = clean_name(name);
        let kind = kind_of(&name, bytes, &limits.kinds)?;
        let dir = self.files_dir()?;
        self.joined(|| {
            self.sweep_uploads()?;
            let hash = sha256_hex(bytes);
            let path = dir.join(&hash);
            if !path.is_file() {
                self.check_room(limits, size, own)?;
                let partial = dir.join(format!(".{hash}"));
                let mut file =
                    std::fs::File::create(&partial).map_err(|error| io(&partial, error))?;
                file.write_all(bytes)
                    .and_then(|()| file.sync_all())
                    .map_err(|error| io(&partial, error))?;
                std::fs::rename(&partial, &path).map_err(|error| io(&path, error))?;
            }
            let (width, height) = image_size(kind, bytes).unzip();
            let at = self.now().0;
            self.conn.execute(
                "INSERT INTO files (post, name, kind, size, hash, width, height, by, at)
                 VALUES (NULL, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![name, kind.word(), size as i64, hash, width, height, by, at],
            )?;
            let id = self.conn.last_insert_rowid();
            Ok(FileRow {
                id,
                post: None,
                name,
                kind,
                size,
                width,
                height,
                removed: false,
                missing: false,
                unnamed: false,
                hash,
                by: by.to_string(),
                at,
            })
        })
    }

    /// Put the uploads `ids` on `post`, written by `by`, each writing
    /// `file.added`. Refused, coded `files`, for more than
    /// [`FILES_PER_POST`], an id that is not `by`'s waiting upload, or one
    /// named twice. Call it inside the post's transaction, so a refusal
    /// stores no post.
    pub(crate) fn attach_files(&self, post: i64, ids: &[i64], by: &str) -> Result<(), StoreError> {
        if ids.is_empty() {
            return Ok(());
        }
        if ids.len() > FILES_PER_POST {
            return Err(refused(
                "files",
                format!(
                    "a post takes at most {FILES_PER_POST} files; this one has {}",
                    ids.len()
                ),
            ));
        }
        self.sweep_uploads()?;
        let mut seen = BTreeSet::new();
        for id in ids {
            if !seen.insert(*id) {
                return Err(refused("files", format!("file {id} is named twice")));
            }
            let row = self.file_rows("WHERE id = ?1", &[id])?.pop();
            let row = match row {
                Some(row) if row.by == by || (owns_all(by) && owns_all(&row.by)) => row,
                _ => {
                    return Err(refused(
                        "files",
                        format!("file {id} is not an upload of yours"),
                    ));
                }
            };
            if row.post.is_some() || row.removed {
                return Err(refused("files", format!("file {id} is already on a post")));
            }
            self.conn.execute(
                "UPDATE files SET post = ?1 WHERE id = ?2",
                params![post, id],
            )?;
            self.audit_file(
                by,
                FILE_ADDED,
                json!({ "post": post, "file": id, "name": row.name, "kind": row.kind, "size": row.size }),
            )?;
            // On the shelf of the post's channel (console-api.md, The
            // channel's shelf).
            self.shelve_file(post, *id, &row.name, by)?;
        }
        Ok(())
    }

    /// Drop the waiting uploads `ids` of `by`'s refused post (t-606): their
    /// rows, and the bytes of each no other row uses. An id that is on a
    /// post, removed, or another's upload is left as it is.
    pub(crate) fn discard_uploads(&self, ids: &[i64], by: &str) -> Result<(), StoreError> {
        if ids.is_empty() {
            return Ok(());
        }
        let dir = self.files_dir()?;
        // Rows go in one transaction; bytes are unlinked in a second, only
        // after the first commits, so a rollback or a failed commit never
        // loses bytes a surviving row needs. Bytes a failed unlink leaves
        // are unused ones, which `purge_files` removes.
        let owns_commit = self.conn.is_autocommit();
        let gone = self.joined(|| {
            let mut gone: Vec<String> = Vec::new();
            for id in ids {
                let Some(row) = self.file(*id)? else { continue };
                let own = row.by == by || (owns_all(by) && owns_all(&row.by));
                if !own || row.post.is_some() || row.removed {
                    continue;
                }
                self.conn.execute("DELETE FROM files WHERE id = ?1", [id])?;
                let used: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM files WHERE hash = ?1 AND removed = 0",
                    [&row.hash],
                    |found| found.get(0),
                )?;
                if used == 0 && !gone.contains(&row.hash) {
                    gone.push(row.hash);
                }
            }
            Ok::<_, StoreError>(gone)
        })?;
        // Inside a caller's transaction the commit is not ours: the bytes
        // stay, and `purge_files` removes them if the rows do go.
        if !owns_commit {
            return Ok(());
        }
        #[cfg(test)]
        tests::between_discards();
        // Counted again in the transaction that unlinks: an identical upload
        // since the commit keeps the bytes, and one that comes now waits and
        // then stores them again.
        self.joined(|| {
            for hash in gone {
                let used: i64 = self.conn.query_row(
                    "SELECT COUNT(*) FROM files WHERE hash = ?1 AND removed = 0",
                    [&hash],
                    |found| found.get(0),
                )?;
                if used > 0 {
                    continue;
                }
                #[cfg(test)]
                tests::after_scan();
                let path = dir.join(&hash);
                if path.is_file() {
                    std::fs::remove_file(&path).map_err(|error| io(&path, error))?;
                }
            }
            Ok(())
        })
    }

    fn audit_file(
        &self,
        by: &str,
        action: &str,
        subject: serde_json::Value,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![by, action, subject.to_string(), self.now().0],
        )?;
        Ok(())
    }

    /// The file `id`, removed or not; `None` when no row has it.
    pub(crate) fn file(&self, id: i64) -> Result<Option<FileRow>, StoreError> {
        Ok(self.file_rows("WHERE id = ?1", &[&id])?.pop())
    }

    /// The files on each of `posts`, in the order they were added.
    pub(crate) fn post_files(
        &self,
        posts: &[i64],
    ) -> Result<BTreeMap<i64, Vec<FileRow>>, StoreError> {
        let mut files: BTreeMap<i64, Vec<FileRow>> = BTreeMap::new();
        if posts.is_empty() {
            return Ok(files);
        }
        let list = posts
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        for row in self.file_rows(&format!("WHERE post IN ({list}) ORDER BY id"), &[])? {
            if let Some(post) = row.post {
                files.entry(post).or_default().push(row);
            }
        }
        Ok(files)
    }

    /// The file `id` for `by` to read: one on a post and not removed, or
    /// `by`'s own upload still within its hour. Refused for anything else,
    /// and when its bytes are gone.
    pub(crate) fn readable_file(&self, id: i64, by: &str) -> Result<FileRow, StoreError> {
        let unknown = || refused("missing", format!("no file {id}"));
        let row = self.file(id)?.ok_or_else(unknown)?;
        if row.removed || (row.post.is_none() && row.by != by && !owns_all(by)) {
            return Err(unknown());
        }
        // A waiting upload past its hour is as good as dropped, whether or
        // not a sweep has run yet.
        if row.post.is_none() && row.at < self.now().0 - UPLOAD_WAIT_MS {
            return Err(unknown());
        }
        if row.missing {
            return Err(refused("missing", format!("file {id}'s bytes are missing")));
        }
        Ok(row)
    }

    /// The bytes of a file [`Store::readable_file`] gives.
    pub(crate) fn file_bytes(&self, row: &FileRow) -> Result<Vec<u8>, StoreError> {
        let path = self.files_dir()?.join(&row.hash);
        std::fs::read(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => {
                refused("missing", format!("file {}'s bytes are missing", row.id))
            }
            _ => io(&path, error),
        })
    }

    /// `length` bytes of file `id` from `offset`, for `by`, as
    /// [`Store::readable_file`] allows; fewer at its end.
    pub(crate) fn read_file_part(
        &self,
        id: i64,
        by: &str,
        offset: u64,
        length: u64,
    ) -> Result<FilePart, StoreError> {
        use std::io::{Read, Seek, SeekFrom};
        let file = self.readable_file(id, by)?;
        let path = self.files_dir()?.join(&file.hash);
        let length = length.min(CHUNK_MAX_BYTES as u64);
        let mut bytes = Vec::new();
        let mut handle = std::fs::File::open(&path).map_err(|error| io(&path, error))?;
        handle
            .seek(SeekFrom::Start(offset))
            .and_then(|_| handle.take(length).read_to_end(&mut bytes))
            .map_err(|error| io(&path, error))?;
        Ok(FilePart { file, bytes })
    }

    /// Remove file `id`, as `by`: the owner may remove any, a role one on
    /// its own post or its own upload. The row stays, marked; the bytes
    /// stay. Writes `file.removed`.
    pub(crate) fn remove_file(&self, id: i64, by: &str) -> Result<FileRow, StoreError> {
        self.joined(|| {
            let row = self
                .file(id)?
                .filter(|row| !row.removed)
                .ok_or_else(|| refused("missing", format!("no file {id}")))?;
            let sender = match row.post {
                Some(post) => Some(self.post(post)?.sender),
                None => Some(row.by.clone()),
            };
            if !owns_all(by) && sender.as_deref() != Some(by) {
                return Err(refused(
                    "files",
                    format!("file {id} is on another's post: only the owner or its sender may remove it"),
                ));
            }
            self.conn
                .execute("UPDATE files SET removed = 1 WHERE id = ?1", [id])?;
            self.audit_file(
                by,
                FILE_REMOVED,
                json!({ "post": row.post, "file": id, "name": row.name, "kind": row.kind, "size": row.size }),
            )?;
            Ok(FileRow {
                removed: true,
                ..row
            })
        })
    }

    /// The hashes in `files/` that no row uses: a removed row does not
    /// count, a waiting upload does.
    pub(crate) fn unused_hashes(&self) -> Result<BTreeMap<String, u64>, StoreError> {
        self.sweep_uploads()?;
        let used: BTreeSet<String> = {
            let mut statement = self
                .conn
                .prepare("SELECT DISTINCT hash FROM files WHERE removed = 0")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut unused = stored(&self.files_dir()?)?;
        unused.retain(|hash, _| !used.contains(hash));
        Ok(unused)
    }

    /// The hashes a row that is not removed uses whose bytes are gone.
    pub(crate) fn missing_hashes(&self) -> Result<Vec<String>, StoreError> {
        let rows = self.file_rows("WHERE removed = 0", &[])?;
        let missing: BTreeSet<String> = rows
            .into_iter()
            .filter(|row| row.missing)
            .map(|row| row.hash)
            .collect();
        Ok(missing.into_iter().collect())
    }

    /// `yard file purge`: the hashes no row uses, deleted when `yes`.
    ///
    /// The scan and the deletes are one transaction, so an upload that
    /// reuses a hash waits for the purge and then stores it again, or got
    /// its row in first and keeps the bytes.
    pub(crate) fn purge_files(&self, yes: bool) -> Result<Purge, StoreError> {
        self.joined(|| {
            let unused = self.unused_hashes()?;
            #[cfg(test)]
            tests::after_scan();
            let dir = self.files_dir()?;
            if yes {
                for hash in unused.keys() {
                    std::fs::remove_file(dir.join(hash)).map_err(|error| io(&dir, error))?;
                }
            }
            Ok(Purge {
                bytes: unused.values().sum(),
                hashes: unused
                    .into_iter()
                    .map(|(hash, bytes)| PurgeHash { hash, bytes })
                    .collect(),
                deleted: yes,
            })
        })
    }

    /// Record that file `file`'s policy blocked a load from `host`: at most
    /// one `file.blocked` a minute for a file. Whether one was written.
    pub(crate) fn file_blocked(&self, file: i64, host: &str) -> Result<bool, StoreError> {
        self.joined(|| {
            if self.file(file)?.is_none() {
                return Ok(false);
            }
            let since = self.now().0 - BLOCKED_EVERY_MS;
            let recent: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM audit WHERE action = ?1 AND at > ?2
                   AND json_extract(subject, '$.file') = ?3)",
                params![FILE_BLOCKED, since, file],
                |row| row.get(0),
            )?;
            if recent {
                return Ok(false);
            }
            self.audit_file(
                "browser",
                FILE_BLOCKED,
                json!({ "file": file, "host": host }),
            )?;
            Ok(true)
        })
    }

    /// Begin a role's upload of `size` bytes named `name`, as `by`: its id.
    pub(crate) fn begin_upload(
        &self,
        name: &str,
        size: u64,
        by: &str,
        limits: &FileLimits,
    ) -> Result<i64, StoreError> {
        if size > limits.max_bytes {
            return Err(too_large(size, limits.max_bytes));
        }
        // The room check and the reservation are one step: two begins
        // cannot both see the room one of them takes.
        self.joined(|| {
            self.sweep_uploads()?;
            self.check_room(limits, size, None)?;
            let dir = self.files_dir()?.join(UPLOADS);
            std::fs::create_dir_all(&dir).map_err(|error| io(&dir, error))?;
            self.conn.execute(
                "INSERT INTO file_uploads (by, name, size, at) VALUES (?1, ?2, ?3, ?4)",
                params![by, name, size as i64, self.now().0],
            )?;
            let id = self.conn.last_insert_rowid();
            let path = dir.join(id.to_string());
            std::fs::File::create(&path).map_err(|error| io(&path, error))?;
            Ok(id)
        })
    }

    fn upload(&self, id: i64, by: &str) -> Result<(String, u64, PathBuf), StoreError> {
        self.sweep_uploads()?;
        let row: Option<(String, String, i64)> = self
            .conn
            .query_row(
                "SELECT by, name, size FROM file_uploads WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        match row {
            Some((owner, name, size)) if owner == by => Ok((
                name,
                size as u64,
                self.files_dir()?.join(UPLOADS).join(id.to_string()),
            )),
            _ => Err(refused("files", format!("no upload {id} of yours is open"))),
        }
    }

    /// Add `bytes` at `offset` to upload `id`, as `by`. Chunks come in
    /// order, each at most [`CHUNK_MAX_BYTES`], never past the size begun,
    /// and only while `limits` still has room for it.
    pub(crate) fn upload_chunk(
        &self,
        id: i64,
        by: &str,
        offset: u64,
        bytes: &[u8],
        limits: &FileLimits,
    ) -> Result<u64, StoreError> {
        // Lookup, length check, room check and append are one step: two
        // chunks at the same offset cannot both see the same length.
        self.joined(|| {
            let (_, size, path) = self.upload(id, by)?;
            if bytes.len() > CHUNK_MAX_BYTES {
                return Err(refused(
                    "size",
                    format!("a chunk is at most {CHUNK_MAX_BYTES} bytes"),
                ));
            }
            let held = std::fs::metadata(&path)
                .map_err(|error| io(&path, error))?
                .len();
            if offset != held {
                return Err(refused(
                    "files",
                    format!("upload {id} holds {held} bytes; a chunk at {offset} is out of order"),
                ));
            }
            if held + bytes.len() as u64 > size {
                return Err(too_large(held + bytes.len() as u64, size));
            }
            self.check_room(limits, 0, None)?;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .map_err(|error| io(&path, error))?;
            file.write_all(bytes).map_err(|error| io(&path, error))?;
            Ok(held + bytes.len() as u64)
        })
    }

    /// End upload `id`, as `by`, whose bytes hash to `hash`: check it as
    /// [`Store::add_file`] does and store it, waiting for its post.
    pub(crate) fn end_upload(
        &self,
        id: i64,
        by: &str,
        hash: &str,
        limits: &FileLimits,
    ) -> Result<FileRow, StoreError> {
        self.joined::<_, StoreError>(|| {
            let (name, size, path) = self.upload(id, by)?;
            let bytes = std::fs::read(&path).map_err(|error| io(&path, error))?;
            let drop = || -> Result<(), StoreError> {
                let _ = std::fs::remove_file(&path);
                self.conn
                    .execute("DELETE FROM file_uploads WHERE id = ?1", [id])?;
                Ok(())
            };
            // A refusal drops the upload too, so the closure returns it as
            // a value: an `Err` would roll the drop back.
            if bytes.len() as u64 != size {
                drop()?;
                return Ok(Err(refused(
                    "size",
                    format!(
                        "upload {id} holds {} bytes, not the {size} begun",
                        bytes.len()
                    ),
                )));
            }
            if sha256_hex(&bytes) != hash.to_ascii_lowercase() {
                drop()?;
                return Ok(Err(refused(
                    "files",
                    format!("upload {id}'s bytes do not match its hash"),
                )));
            }
            let added = self.store_file(&name, &bytes, by, limits, Some(id));
            drop()?;
            Ok(added)
        })?
    }
}

#[cfg(test)]
mod tests;
