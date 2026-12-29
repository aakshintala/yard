//! Pictures: one per name, a role's or the owner's, and a role's close-up of
//! it, drawn at small sizes (t-2741)
//! (`docs/design/console-api.md`, Amendment 2026-12-05 (6), ticket 32).
//!
//! A picture is a PNG, JPEG or WebP, told by its leading bytes whatever its
//! name or the header it came with; at most [`PICTURE_MAX_BYTES`]; between
//! [`PICTURE_MIN_SIDE`] and [`PICTURE_MAX_SIDE`] pixels a side, read from
//! the file's own header. Nothing is decoded or re-encoded: the bytes are
//! stored as sent. SVG is refused, as is anything else.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::json;

use super::{Store, StoreError};

/// The largest picture, in bytes.
pub(crate) const PICTURE_MAX_BYTES: usize = 512 * 1024;
/// The fewest pixels a side may have.
pub(crate) const PICTURE_MIN_SIDE: u32 = 64;
/// The most pixels a side may have.
pub(crate) const PICTURE_MAX_SIDE: u32 = 1024;

/// The audit action a picture set writes.
pub(crate) const PICTURE_SET: &str = "picture.set";
/// The audit action a picture cleared writes.
pub(crate) const PICTURE_CLEARED: &str = "picture.cleared";

/// The type of a picture, from its leading bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PictureType {
    Png,
    Jpeg,
    Webp,
}

impl PictureType {
    /// The media type it is served with.
    pub(crate) fn mime(self) -> &'static str {
        match self {
            PictureType::Png => "image/png",
            PictureType::Jpeg => "image/jpeg",
            PictureType::Webp => "image/webp",
        }
    }

    fn from_mime(mime: &str) -> Option<PictureType> {
        [PictureType::Png, PictureType::Jpeg, PictureType::Webp]
            .into_iter()
            .find(|kind| kind.mime() == mime)
    }
}

/// A stored picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) kind: PictureType,
    pub(crate) bytes: Vec<u8>,
    /// SHA-256 of the bytes, lowercase hex.
    pub(crate) hash: String,
}

/// What setting a picture stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct PictureSet {
    pub(crate) name: String,
    #[serde(rename = "type")]
    pub(crate) mime: &'static str,
    pub(crate) size: usize,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) hash: String,
    /// Whether setting it cleared a close-up of the picture before.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) small_cleared: bool,
}

/// The table of full pictures.
const FULL: &str = "pictures";
/// The table of close-ups.
const SMALL: &str = "small_pictures";

fn refused(code: &'static str, reason: impl Into<String>) -> StoreError {
    StoreError::Picture {
        code,
        reason: reason.into(),
    }
}

/// The reason given for a picture of `len` bytes, over the limit.
pub(crate) fn too_large(len: usize) -> String {
    format!(
        "the picture is {} KB; the most is {} KB",
        len.div_ceil(1024),
        PICTURE_MAX_BYTES / 1024
    )
}

/// Check `bytes` as a picture: its type and its size in pixels, or the
/// refusal, coded `size`, `type` or `dimensions`.
pub(crate) fn check_picture(bytes: &[u8]) -> Result<(PictureType, u32, u32), StoreError> {
    if bytes.len() > PICTURE_MAX_BYTES {
        return Err(refused("size", too_large(bytes.len())));
    }
    let kind = sniff(bytes).ok_or_else(|| {
        let text = bytes
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(bytes)
            .trim_ascii_start();
        match text.starts_with(b"<") {
            true => refused(
                "type",
                "an SVG or other markup is refused: it can carry script; send a PNG, JPEG or WebP",
            ),
            false => refused(
                "type",
                "the file is not a PNG, JPEG or WebP by its leading bytes",
            ),
        }
    })?;
    let (width, height) = dimensions(kind, bytes).ok_or_else(|| {
        refused(
            "dimensions",
            format!(
                "the {} header does not give its size in pixels",
                kind.mime()
            ),
        )
    })?;
    let side = PICTURE_MIN_SIDE..=PICTURE_MAX_SIDE;
    if !side.contains(&width) || !side.contains(&height) {
        return Err(refused(
            "dimensions",
            format!(
                "the picture is {width} by {height} pixels; each side must be \
                 {PICTURE_MIN_SIDE} to {PICTURE_MAX_SIDE}"
            ),
        ));
    }
    Ok((kind, width, height))
}

fn sniff(bytes: &[u8]) -> Option<PictureType> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(PictureType::Png)
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(PictureType::Jpeg)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(PictureType::Webp)
    } else {
        None
    }
}

fn be16(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 2)?;
    Some(u32::from(b[0]) << 8 | u32::from(b[1]))
}

fn le(bytes: &[u8], at: usize, len: usize) -> Option<u32> {
    let b = bytes.get(at..at + len)?;
    Some(
        b.iter()
            .rev()
            .fold(0u32, |value, byte| value << 8 | u32::from(*byte)),
    )
}

/// Width and height from the file's own header.
pub(super) fn dimensions(kind: PictureType, bytes: &[u8]) -> Option<(u32, u32)> {
    match kind {
        // The first chunk is IHDR: width and height, 4 bytes each, big-endian.
        PictureType::Png => {
            if bytes.get(12..16)? != b"IHDR" {
                return None;
            }
            let word = |at: usize| -> Option<u32> {
                Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
            };
            Some((word(16)?, word(20)?))
        }
        // The first start-of-frame segment: precision, height, width.
        PictureType::Jpeg => {
            let mut at = 2;
            loop {
                if *bytes.get(at)? != 0xff {
                    return None;
                }
                while *bytes.get(at)? == 0xff {
                    at += 1;
                }
                let marker = *bytes.get(at)?;
                at += 1;
                match marker {
                    0x01 | 0xd0..=0xd7 => continue,
                    // End of image or start of scan before any frame.
                    0xd9 | 0xda => return None,
                    _ => {}
                }
                let length = be16(bytes, at)? as usize;
                if length < 2 {
                    return None;
                }
                if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
                    return Some((be16(bytes, at + 5)?, be16(bytes, at + 3)?));
                }
                at += length;
            }
        }
        // The first chunk: lossy (`VP8 `), lossless (`VP8L`) or extended
        // (`VP8X`), each with its own layout.
        PictureType::Webp => match bytes.get(12..16)? {
            b"VP8 " => {
                if bytes.get(23..26)? != [0x9d, 0x01, 0x2a] {
                    return None;
                }
                Some((le(bytes, 26, 2)? & 0x3fff, le(bytes, 28, 2)? & 0x3fff))
            }
            b"VP8L" => {
                if *bytes.get(20)? != 0x2f {
                    return None;
                }
                let bits = le(bytes, 21, 4)?;
                Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => Some((le(bytes, 24, 3)? + 1, le(bytes, 27, 3)? + 1)),
            _ => None,
        },
    }
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl Store {
    /// Set `name`'s picture to `bytes`, as `by`, replacing any it had, and
    /// clearing its close-up, which shows the old one. Refused, storing
    /// nothing, for bytes [`check_picture`] refuses. Writes `picture.set`
    /// to the audit, and `picture.cleared` for a close-up cleared.
    pub(crate) fn set_picture(
        &self,
        name: &str,
        bytes: &[u8],
        by: &str,
    ) -> Result<PictureSet, StoreError> {
        let mut set = checked(name, bytes)?;
        self.joined(|| {
            self.put_picture(FULL, &set, bytes, by)?;
            set.small_cleared = self.drop_picture(SMALL, name, by)?;
            Ok::<_, StoreError>(())
        })?;
        Ok(set)
    }

    /// Set the close-up of `name`'s picture, replacing any it had. Refused,
    /// storing nothing, as [`Store::set_picture`] refuses, and when `name`
    /// has no picture.
    pub(crate) fn set_small_picture(
        &self,
        name: &str,
        bytes: &[u8],
        by: &str,
    ) -> Result<PictureSet, StoreError> {
        let set = checked(name, bytes)?;
        self.joined(|| {
            if self.picture(name)?.is_none() {
                return Err(refused(
                    "no_picture",
                    format!("{name} has no picture: set the picture first, then its close-up"),
                ));
            }
            self.put_picture(SMALL, &set, bytes, by)
        })?;
        Ok(set)
    }

    /// Clear `name`'s picture and its close-up, as `by`. Whether it had a
    /// picture: with none, nothing is written.
    pub(crate) fn clear_picture(&self, name: &str, by: &str) -> Result<bool, StoreError> {
        self.joined(|| {
            let had = self.drop_picture(FULL, name, by)?;
            self.drop_picture(SMALL, name, by)?;
            Ok(had)
        })
    }

    /// Clear only the close-up of `name`'s picture, as `by`. Whether it had
    /// one: with none, nothing is written.
    pub fn clear_small_picture(&self, name: &str, by: &str) -> Result<bool, StoreError> {
        self.joined(|| self.drop_picture(SMALL, name, by))
    }

    fn put_picture(
        &self,
        table: &str,
        set: &PictureSet,
        bytes: &[u8],
        by: &str,
    ) -> Result<(), StoreError> {
        let at = self.now();
        self.conn.execute(
            &format!(
                "INSERT INTO {table} (name, type, bytes, size, hash, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (name) DO UPDATE SET
                   type = ?2, bytes = ?3, size = ?4, hash = ?5, at = ?6"
            ),
            params![set.name, set.mime, bytes, set.size as i64, set.hash, at.0],
        )?;
        let subject =
            json!({ "name": set.name, "type": set.mime, "size": set.size, "hash": set.hash });
        self.audit_picture(table, PICTURE_SET, subject, by)
    }

    fn drop_picture(&self, table: &str, name: &str, by: &str) -> Result<bool, StoreError> {
        let gone = self
            .conn
            .execute(&format!("DELETE FROM {table} WHERE name = ?1"), [name])?;
        if gone > 0 {
            self.audit_picture(table, PICTURE_CLEARED, json!({ "name": name }), by)?;
        }
        Ok(gone > 0)
    }

    fn audit_picture(
        &self,
        table: &str,
        action: &str,
        mut subject: serde_json::Value,
        by: &str,
    ) -> Result<(), StoreError> {
        if table == SMALL {
            subject["small"] = true.into();
        }
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![by, action, subject.to_string(), self.now().0],
        )?;
        Ok(())
    }

    /// `name`'s picture, `None` when it has none.
    pub(crate) fn picture(&self, name: &str) -> Result<Option<Picture>, StoreError> {
        self.picture_in(FULL, name)
    }

    /// The close-up of `name`'s picture, `None` when it has none.
    pub(crate) fn small_picture(&self, name: &str) -> Result<Option<Picture>, StoreError> {
        self.picture_in(SMALL, name)
    }

    fn picture_in(&self, table: &str, name: &str) -> Result<Option<Picture>, StoreError> {
        let row = self
            .conn
            .query_row(
                &format!("SELECT type, bytes, hash FROM {table} WHERE name = ?1"),
                [name],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.and_then(|(mime, bytes, hash)| {
            PictureType::from_mime(&mime).map(|kind| Picture { kind, bytes, hash })
        }))
    }

    /// The content hash of every name's picture.
    pub(crate) fn picture_hashes(&self) -> Result<BTreeMap<String, String>, StoreError> {
        self.hashes_in(FULL)
    }

    /// The content hash of every close-up.
    pub(crate) fn small_picture_hashes(&self) -> Result<BTreeMap<String, String>, StoreError> {
        self.hashes_in(SMALL)
    }

    fn hashes_in(&self, table: &str) -> Result<BTreeMap<String, String>, StoreError> {
        let mut statement = self
            .conn
            .prepare(&format!("SELECT name, hash FROM {table}"))?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// What storing `bytes` as `name`'s picture would set, or the refusal.
fn checked(name: &str, bytes: &[u8]) -> Result<PictureSet, StoreError> {
    let (kind, width, height) = check_picture(bytes)?;
    Ok(PictureSet {
        name: name.to_string(),
        mime: kind.mime(),
        size: bytes.len(),
        width,
        height,
        hash: sha256_hex(bytes),
        small_cleared: false,
    })
}

/// Headers of each accepted type, with no image data after them: enough
/// for [`check_picture`], which reads only the header.
#[cfg(test)]
pub mod samples {
    pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        out.extend(width.to_be_bytes());
        out.extend(height.to_be_bytes());
        out.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        out
    }

    pub(crate) fn jpeg(width: u16, height: u16) -> Vec<u8> {
        // SOI, an APP0 segment, then a baseline frame header.
        let mut out = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10];
        out.extend(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        out.extend([0xff, 0xc0, 0x00, 0x11, 0x08]);
        out.extend(height.to_be_bytes());
        out.extend(width.to_be_bytes());
        out.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        out
    }

    pub(crate) fn webp_lossy(width: u16, height: u16) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0".to_vec();
        out.extend([0, 0, 0, 0x9d, 0x01, 0x2a]);
        out.extend(width.to_le_bytes());
        out.extend(height.to_le_bytes());
        out
    }

    pub(crate) fn webp_lossless(width: u32, height: u32) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f".to_vec();
        let bits = (width - 1) | (height - 1) << 14;
        out.extend(bits.to_le_bytes());
        out
    }

    pub(crate) fn webp_extended(width: u32, height: u32) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        out.extend(&(width - 1).to_le_bytes()[..3]);
        out.extend(&(height - 1).to_le_bytes()[..3]);
        out
    }

    /// A GIF of a fine size, with no image data: a wrong type.
    pub(crate) fn gif() -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend(200u16.to_le_bytes());
        out.extend(200u16.to_le_bytes());
        // The rest of the screen descriptor, then the trailer.
        out.extend([0, 0, 0, 0x3b]);
        out
    }

    pub(crate) const SVG: &[u8] =
        b"\xef\xbb\xbf <svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
}

#[cfg(test)]
mod tests {
    use super::samples::*;
    use super::*;
    use crate::store::testing::store;

    fn code(result: Result<impl std::fmt::Debug, StoreError>) -> &'static str {
        match result {
            Err(StoreError::Picture { code, .. }) => code,
            other => panic!("not a picture refusal: {other:?}"),
        }
    }

    #[test]
    fn each_type_is_told_by_its_bytes_with_its_size_from_its_header() {
        assert_eq!(
            check_picture(&png(64, 1024)).unwrap(),
            (PictureType::Png, 64, 1024)
        );
        assert_eq!(
            check_picture(&jpeg(300, 200)).unwrap(),
            (PictureType::Jpeg, 300, 200)
        );
        assert_eq!(
            check_picture(&webp_lossy(640, 480)).unwrap(),
            (PictureType::Webp, 640, 480)
        );
        assert_eq!(
            check_picture(&webp_lossless(128, 96)).unwrap(),
            (PictureType::Webp, 128, 96)
        );
        assert_eq!(
            check_picture(&webp_extended(1024, 64)).unwrap(),
            (PictureType::Webp, 1024, 64)
        );
    }

    #[test]
    fn a_wrong_type_an_svg_a_large_file_and_one_out_of_bounds_are_refused() {
        assert_eq!(code(check_picture(&gif())), "type");
        assert_eq!(code(check_picture(b"")), "type");
        let svg = check_picture(SVG).unwrap_err().to_string();
        assert!(svg.contains("SVG"), "{svg}");
        let mut large = png(200, 200);
        large.resize(PICTURE_MAX_BYTES + 1, 0);
        assert_eq!(code(check_picture(&large)), "size");
        let mut at_most = png(200, 200);
        at_most.resize(PICTURE_MAX_BYTES, 0);
        assert!(check_picture(&at_most).is_ok());
        for bytes in [
            png(63, 200),
            png(200, 1025),
            jpeg(2000, 100),
            webp_lossy(32, 32),
            webp_lossless(1025, 64),
            webp_extended(64, 4000),
        ] {
            assert_eq!(code(check_picture(&bytes)), "dimensions");
        }
        // A header cut short gives no size.
        assert_eq!(code(check_picture(&png(200, 200)[..18])), "dimensions");
        assert_eq!(code(check_picture(&[0xff, 0xd8, 0xff, 0xd9])), "dimensions");
    }

    #[test]
    fn a_picture_is_set_replaced_and_cleared_and_each_change_is_audited() {
        let (store, _clock) = store();
        assert_eq!(store.picture("flywheel").unwrap(), None);
        let first = store
            .set_picture("flywheel", &png(100, 100), "flywheel")
            .unwrap();
        assert_eq!(first.mime, "image/png");
        let jpeg = jpeg(100, 100);
        let second = store.set_picture("flywheel", &jpeg, "flywheel").unwrap();
        assert_ne!(first.hash, second.hash);
        let stored = store.picture("flywheel").unwrap().unwrap();
        assert_eq!(
            (stored.kind, &stored.bytes, &stored.hash),
            (PictureType::Jpeg, &jpeg, &second.hash)
        );
        assert_eq!(
            store.picture_hashes().unwrap(),
            BTreeMap::from([("flywheel".to_string(), second.hash.clone())])
        );
        // A refused picture stores nothing and leaves the one there.
        assert_eq!(
            code(store.set_picture("flywheel", &gif(), "flywheel")),
            "type"
        );
        assert_eq!(code(store.set_picture("owner", SVG, "owner")), "type");
        assert_eq!(store.picture("flywheel").unwrap().unwrap().bytes, jpeg);
        assert_eq!(store.picture("owner").unwrap(), None);
        assert!(store.clear_picture("flywheel", "flywheel").unwrap());
        assert!(!store.clear_picture("flywheel", "flywheel").unwrap());
        assert_eq!(store.picture("flywheel").unwrap(), None);
        let audited: Vec<String> = store
            .conn
            .prepare("SELECT action FROM audit ORDER BY seq")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(audited, [PICTURE_SET, PICTURE_SET, PICTURE_CLEARED]);
    }

    #[test]
    fn a_close_up_needs_a_picture_and_goes_when_the_picture_changes_or_is_cleared() {
        let (store, _clock) = store();
        let close = png(64, 64);
        let set_small = |bytes: &[u8]| store.set_small_picture("flywheel", bytes, "flywheel");
        let set = |bytes: &[u8]| store.set_picture("flywheel", bytes, "flywheel").unwrap();
        assert_eq!(code(set_small(&close)), "no_picture");
        assert_eq!(store.small_picture("flywheel").unwrap(), None);
        set(&png(100, 100));
        set_small(&png(65, 65)).unwrap();
        let second = set_small(&close).unwrap();
        assert_eq!(
            store.small_picture_hashes().unwrap()["flywheel"],
            second.hash
        );
        assert!(store.clear_small_picture("flywheel", "flywheel").unwrap());
        assert!(!store.clear_small_picture("flywheel", "flywheel").unwrap());
        assert!(store.picture("flywheel").unwrap().is_some());

        set_small(&close).unwrap();
        assert!(set(&jpeg(100, 100)).small_cleared);
        assert_eq!(store.small_picture("flywheel").unwrap(), None);
        set_small(&close).unwrap();
        assert!(store.clear_picture("flywheel", "flywheel").unwrap());
        assert_eq!(store.small_picture("flywheel").unwrap(), None);
        assert_eq!(store.picture("flywheel").unwrap(), None);

        let audited: Vec<(String, bool)> = store
            .conn
            .prepare("SELECT action, subject FROM audit ORDER BY seq")
            .unwrap()
            .query_map([], |row| {
                let subject: String = row.get(1)?;
                Ok((row.get(0)?, subject.contains("\"small\":true")))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let was_set = |small| (PICTURE_SET.to_string(), small);
        let cleared = |small| (PICTURE_CLEARED.to_string(), small);
        assert_eq!(
            audited,
            [
                was_set(false),
                was_set(true),
                was_set(true),
                cleared(true),
                was_set(true),
                was_set(false),
                cleared(true),
                was_set(true),
                cleared(false),
                cleared(true),
            ]
        );
    }
}
