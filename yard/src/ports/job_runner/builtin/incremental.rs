//! Incremental reads of a running job's session log.
//!
//! A cursor is only an optimization: when a caller asks for a different line,
//! or the file changes identity or shrinks, the line number is found again
//! from the start. The worker's acknowledged line number remains authoritative.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};

use super::EVENTS;

#[derive(Default)]
struct Cursor {
    identity: Option<(u64, u64)>,
    offset: u64,
    next: u64,
    skip: u64,
    pending: Vec<u8>,
}

static CURSORS: OnceLock<Mutex<HashMap<PathBuf, Cursor>>> = OnceLock::new();

/// Read from the line yardd expects, keeping bytes that are not yet a line.
pub(super) fn read(dir: &Path, from: u64, max: u64) -> io::Result<(Vec<Value>, bool, bool)> {
    let ended = dir.join("exit").is_file();
    let path = dir.join(EVENTS);
    let mut cursors = CURSORS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Discard removed jobs without evicting cursors for still-active logs.
    if cursors.len() >= 256 && !cursors.contains_key(&path) {
        cursors.retain(|path, _| path.is_file());
    }
    let cursor = cursors.entry(path.clone()).or_default();
    let mut file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            *cursor = Cursor::default();
            return Ok((Vec::new(), true, false));
        }
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    let identity = (metadata.dev(), metadata.ino());
    if cursor.identity != Some(identity) || metadata.len() < cursor.offset || cursor.next != from {
        *cursor = Cursor {
            identity: Some(identity),
            next: from,
            skip: from,
            ..Cursor::default()
        };
    }
    file.seek(io::SeekFrom::Start(cursor.offset))?;
    let before = cursor.pending.len();
    if let Err(error) = file.read_to_end(&mut cursor.pending) {
        cursor.pending.truncate(before);
        return Err(error);
    }
    cursor.offset += (cursor.pending.len() - before) as u64;
    let partial = !ended && cursor.pending.last().is_some_and(|byte| *byte != b'\n');
    let whole = if ended {
        cursor.pending.len()
    } else {
        cursor
            .pending
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1)
    };
    let mut lines = Vec::new();
    let mut consumed = 0;
    let mut bytes = 0u64;
    for line in cursor.pending[..whole].split_inclusive(|byte| *byte == b'\n') {
        if cursor.skip > 0 {
            cursor.skip -= 1;
        } else {
            if !lines.is_empty() && bytes >= max {
                break;
            }
            bytes += line.len() as u64;
            let content = line.strip_suffix(b"\n").unwrap_or(line);
            lines.push(
                serde_json::from_slice(content)
                    .unwrap_or_else(|_| json!({"kind": "unreadable", "text": ""})),
            );
        }
        consumed += line.len();
    }
    cursor.pending.drain(..consumed);
    cursor.next += lines.len() as u64;
    Ok((lines, consumed == whole, partial))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn running_log_keeps_partial_lines_and_recovers_after_replacement_or_restart() {
        let dir = crate::testing::TempDir::new("builtin", "incremental-log");
        let path = dir.join(EVENTS);
        std::fs::write(&path, b"{\"n\":0}\n{\"n\":").unwrap();
        let (lines, eof, partial) = read(&dir, 0, 100).unwrap();
        assert_eq!(lines, vec![json!({"n": 0})]);
        assert!(eof && partial);
        assert_eq!(read(&dir, 1, 100).unwrap(), (vec![], true, true));
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"1}\n")
            .unwrap();
        assert_eq!(
            read(&dir, 1, 100).unwrap(),
            (vec![json!({"n": 1})], true, false)
        );

        // A shorter file starts over, even when it is the same inode.
        std::fs::write(&path, b"{\"n\":2}\n").unwrap();
        assert_eq!(read(&dir, 2, 100).unwrap(), (vec![], true, false));
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"n\":3}\n{\"n\":4}\n")
            .unwrap();
        assert_eq!(
            read(&dir, 2, 100).unwrap(),
            (vec![json!({"n": 4})], true, false)
        );
        // A replacement can be longer than the old file.
        let replacement = dir.join("replacement");
        std::fs::write(
            &replacement,
            b"{\"n\":3}\n{\"n\":4}\n{\"n\":5}\n{\"n\":6}\n",
        )
        .unwrap();
        std::fs::rename(replacement, &path).unwrap();
        assert_eq!(
            read(&dir, 3, 100).unwrap(),
            (vec![json!({"n": 6})], true, false)
        );

        // A new worker has no cursor and finds yardd's line number again.
        CURSORS.get().unwrap().lock().unwrap().remove(&path);
        assert_eq!(
            read(&dir, 1, 100).unwrap(),
            (
                vec![json!({"n": 4}), json!({"n": 5}), json!({"n": 6})],
                true,
                false
            )
        );
        assert_eq!(read(&dir, 4, 100).unwrap(), (vec![], true, false));
    }

    #[test]
    fn batches_can_be_retried_and_an_ended_partial_line_is_delivered() {
        let dir = crate::testing::TempDir::new("builtin", "incremental-batches");
        std::fs::write(dir.join(EVENTS), b"{\"n\":0}\n{\"n\":1}\n{\"n\":2}").unwrap();
        assert_eq!(
            read(&dir, 0, 1).unwrap(),
            (vec![json!({"n": 0})], false, true)
        );
        assert_eq!(
            read(&dir, 0, 1).unwrap(),
            (vec![json!({"n": 0})], false, true)
        );
        assert_eq!(
            read(&dir, 1, 1).unwrap(),
            (vec![json!({"n": 1})], true, true)
        );
        std::fs::write(dir.join("exit"), "0").unwrap();
        assert_eq!(
            read(&dir, 2, 1).unwrap(),
            (vec![json!({"n": 2})], true, false)
        );
    }
}
