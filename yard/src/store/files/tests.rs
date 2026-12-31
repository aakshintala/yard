use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::store::picture_samples;
use crate::store::{NewPost, PostKind};
use crate::values::clock::fake::FakeClock;
use crate::values::ids::Timestamp;

thread_local! {
    /// Run by the purge on this thread between its scan and its deletes.
    static AFTER_SCAN: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// The free space the store reads on this thread, in place of the disk's.
    static FREE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// The disk's free space, or the figure a test on this thread set, so a
/// test of the floor does not race other writers to the same disk.
pub(super) fn free_bytes(dir: &Path) -> Option<u64> {
    FREE.with(|free| free.get())
        .or_else(|| crate::local_effects::free_bytes(dir))
}

thread_local! {
    /// Run by a discard on this thread between its two transactions.
    static BETWEEN_DISCARDS: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn between_discards() {
    BETWEEN_DISCARDS.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            hook();
        }
    });
}

pub(super) fn after_scan() {
    AFTER_SCAN.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            hook();
        }
    });
}

struct World {
    dir: PathBuf,
    store: Store,
    clock: Arc<FakeClock>,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn world(name: &str) -> World {
    let dir = crate::store::testing::temp_path(&format!("files-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&dir.join("yard.db"), clock.clone()).unwrap();
    World { dir, store, clock }
}

/// Limits that take any disk: the test's disk may be nearly full.
fn limits() -> FileLimits {
    FileLimits {
        floor_bytes: 0,
        ..FileLimits::default()
    }
}

fn code<T: std::fmt::Debug>(result: Result<T, StoreError>) -> &'static str {
    match result {
        Err(StoreError::File { code, .. }) => code,
        other => panic!("not a refused file: {other:?}"),
    }
}

fn post(store: &Store, sender: &str) -> i64 {
    store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: Some("all".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "see the files".to_string(),
        })
        .unwrap()
        .id
}

const HTML: &[u8] = b"<!doctype html><script>alert(1)</script>";

#[test]
fn an_image_or_pdf_is_told_by_its_bytes_and_text_by_its_name() {
    let world = world("kinds");
    let add = |name: &str, bytes: &[u8]| world.store.add_file(name, bytes, "surveyor", &limits());
    // A PNG named a.html is a PNG, with its size from its header.
    let png = add("a.html", &picture_samples::png(300, 200)).unwrap();
    assert_eq!(
        (png.kind, png.width, png.height),
        (FileKind::Png, Some(300), Some(200))
    );
    // HTML named a.png is not an image: its name makes it plain text.
    assert_eq!(add("a.png", HTML).unwrap().kind, FileKind::Text);
    assert_eq!(add("a.html", HTML).unwrap().kind, FileKind::Html);
    assert_eq!(add("A.HTM", HTML).unwrap().kind, FileKind::Html);
    assert_eq!(add("p.pdf.txt", b"%PDF-1.7\n").unwrap().kind, FileKind::Pdf);
    assert_eq!(
        add("g", &picture_samples::gif()).unwrap().kind,
        FileKind::Gif
    );
    for (name, kind) in [
        ("d.svg", FileKind::Svg),
        ("d.md", FileKind::Markdown),
        ("d.csv", FileKind::Csv),
        ("d.json", FileKind::Json),
        ("README", FileKind::Text),
    ] {
        let row = add(name, b"x").unwrap();
        assert_eq!((row.kind, row.width), (kind, None), "{name}");
    }
    // A signature with no image behind it is not an image, and nothing
    // else is made of bytes that are not text.
    // It is kept as a download, `other`, never as an image (D-318-3).
    for (name, bytes) in [
        ("a.png", b"\x89PNG\r\n\x1a\nnot a png".to_vec()),
        ("a.jpg", vec![0xff, 0xd8, 0xff, 0x00, 0x01]),
        ("a.webp", b"RIFF\0\0\0\0WEBPnot a webp".to_vec()),
        ("a.png", picture_samples::png(0, 5)),
    ] {
        let row = add(name, &bytes).unwrap();
        assert_eq!((row.kind, row.width), (FileKind::Other, None), "{name}");
    }
    // `other` is taken even when `file_kinds` lists only one kind.
    let only_png = FileLimits {
        kinds: [FileKind::Png].into_iter().collect(),
        ..limits()
    };
    let junk = world
        .store
        .add_file("a.png", b"\x89PNG\r\n\x1a\njunk", "surveyor", &only_png)
        .unwrap();
    assert_eq!(junk.kind, FileKind::Other);
    // A GIF's header is ASCII, so ASCII text under it reads as text.
    assert_eq!(
        add("a.md", b"GIF89a hello").unwrap().kind,
        FileKind::Markdown
    );
    // Text with a NUL byte, and bytes that are not UTF-8, are refused.
    assert_eq!(code(add("a.txt", b"one\0two")), "kind");
    assert_eq!(code(add("a.txt", &[0xff, 0xfe, 0x00])), "kind");
    // A kind not listed is refused.
    let only_png = FileLimits {
        kinds: [FileKind::Png].into_iter().collect(),
        ..limits()
    };
    assert_eq!(
        code(world.store.add_file("a.html", HTML, "surveyor", &only_png)),
        "kind"
    );
}

#[test]
fn a_file_is_stored_once_by_its_hash_and_its_name_is_cleaned() {
    let world = world("stored");
    let one = world
        .store
        .add_file("../../etc/räksmörgås.html", HTML, "surveyor", &limits())
        .unwrap();
    let two = world
        .store
        .add_file("C:\\tmp\\b.html", HTML, "surveyor", &limits())
        .unwrap();
    assert_eq!(one.name, "räksmörgås.html");
    assert_eq!(two.name, "b.html");
    assert_eq!(one.hash, two.hash);
    let dir = world.store.files_dir().unwrap();
    assert_eq!(std::fs::read(dir.join(&one.hash)).unwrap(), HTML);
    let names: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert_eq!(names.len(), 1);
    let long = "é".repeat(100) + ".md";
    let kept = world
        .store
        .add_file(&long, b"x", "surveyor", &limits())
        .unwrap();
    assert!(kept.name.len() <= FILE_NAME_MAX);
    assert_eq!(clean_name("dir/"), "file");
}

#[test]
fn a_file_over_the_size_the_total_or_the_disk_floor_is_refused() {
    let world = world("size");
    let small = FileLimits {
        max_bytes: 10,
        ..limits()
    };
    assert_eq!(
        code(world.store.add_file("a.txt", &[b'a'; 11], "r", &small)),
        "size"
    );
    let total = FileLimits {
        max_total: 15,
        ..limits()
    };
    world
        .store
        .add_file("a.txt", &[b'a'; 10], "r", &total)
        .unwrap();
    assert_eq!(
        code(world.store.add_file("b.txt", &[b'b'; 10], "r", &total)),
        "size"
    );
    // The same bytes again take no more room.
    world
        .store
        .add_file("c.txt", &[b'a'; 10], "r", &total)
        .unwrap();
    let floor = FileLimits {
        floor_bytes: u64::MAX,
        ..limits()
    };
    assert_eq!(
        code(world.store.add_file("d.txt", b"d", "r", &floor)),
        "size"
    );
}

#[test]
fn the_space_used_is_the_count_the_upload_check_refuses_at() {
    let world = world("used");
    let at = |max_total| FileLimits {
        max_total,
        ..limits()
    };
    assert_eq!(world.store.files_used_bytes().unwrap(), 0);
    world
        .store
        .add_file("a.txt", &[b'a'; 10], "r", &at(15))
        .unwrap();
    world
        .store
        .add_file("b.txt", &[b'b'; 5], "r", &at(15))
        .unwrap();
    // The same bytes again are held once.
    world
        .store
        .add_file("c.txt", &[b'a'; 10], "r", &at(15))
        .unwrap();
    let used = world.store.files_used_bytes().unwrap();
    assert_eq!(used, 15);
    // The check refuses at the figure it reads: one more byte over it, none under.
    assert_eq!(
        code(world.store.add_file("d.txt", b"d", "r", &at(used))),
        "size"
    );
    world
        .store
        .add_file("d.txt", b"d", "r", &at(used + 1))
        .unwrap();
    assert_eq!(world.store.files_used_bytes().unwrap(), used + 1);
}

#[test]
fn a_post_takes_its_own_uploads_and_up_to_ten() {
    let world = world("attach");
    let store = &world.store;
    let ids: Vec<i64> = (0..11)
        .map(|n| {
            store
                .add_file(
                    &format!("{n}.txt"),
                    format!("{n}").as_bytes(),
                    "surveyor",
                    &limits(),
                )
                .unwrap()
                .id
        })
        .collect();
    let first = post(store, "surveyor");
    assert_eq!(code(store.attach_files(first, &ids, "surveyor")), "files");
    assert_eq!(code(store.attach_files(first, &[999], "surveyor")), "files");
    // Another role's upload is not this one's to attach.
    assert_eq!(
        code(store.attach_files(first, &ids[..1], "flywheel")),
        "files"
    );
    store.attach_files(first, &ids[..10], "surveyor").unwrap();
    let second = post(store, "surveyor");
    // A used one.
    assert_eq!(
        code(store.attach_files(second, &ids[..1], "surveyor")),
        "files"
    );
    let files = store.post_files(&[first, second]).unwrap();
    assert_eq!(files[&first].len(), 10);
    assert!(!files.contains_key(&second));
    let added: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM audit WHERE action = 'file.added'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(added, 10);
}

#[test]
fn an_upload_left_an_hour_is_dropped_and_purge_leaves_a_waiting_one() {
    let world = world("waiting");
    let store = &world.store;
    let old = store
        .add_file("old.txt", b"old", "surveyor", &limits())
        .unwrap();
    world.clock.advance(Duration::from_secs(30 * 60));
    let waiting = store
        .add_file("new.txt", b"new", "surveyor", &limits())
        .unwrap();
    // Purge counts the waiting upload as used.
    assert!(store.purge_files(false).unwrap().hashes.is_empty());
    world.clock.advance(Duration::from_secs(31 * 60));
    store.sweep_uploads().unwrap();
    assert!(store.file(old.id).unwrap().is_none());
    assert!(store.file(waiting.id).unwrap().is_some());
    let post = post(store, "surveyor");
    assert_eq!(
        code(store.attach_files(post, &[old.id], "surveyor")),
        "files"
    );
    let listed = store.purge_files(false).unwrap();
    assert_eq!(
        listed.hashes,
        vec![PurgeHash {
            hash: old.hash.clone(),
            bytes: old.size
        }]
    );
    let dir = store.files_dir().unwrap();
    assert!(
        dir.join(&old.hash).is_file(),
        "purge deletes only with --yes"
    );
    store.purge_files(true).unwrap();
    assert!(!dir.join(&old.hash).exists());
    assert!(dir.join(&waiting.hash).is_file());
}

#[test]
fn removing_keeps_the_bytes_and_only_the_owner_or_the_sender_may() {
    let world = world("remove");
    let store = &world.store;
    let file = store
        .add_file("a.md", b"# a", "surveyor", &limits())
        .unwrap();
    let post = post(store, "surveyor");
    store.attach_files(post, &[file.id], "surveyor").unwrap();
    assert_eq!(code(store.remove_file(file.id, "flywheel")), "files");
    // Every role reads a file on a post.
    assert!(store.readable_file(file.id, "flywheel").is_ok());
    assert!(store.remove_file(file.id, "surveyor").unwrap().removed);
    assert_eq!(code(store.readable_file(file.id, "surveyor")), "missing");
    assert_eq!(code(store.remove_file(file.id, "owner")), "missing");
    let dir = store.files_dir().unwrap();
    assert!(dir.join(&file.hash).is_file());
    // A removed row does not keep its bytes from a purge.
    assert_eq!(
        store.purge_files(false).unwrap().hashes,
        vec![PurgeHash {
            hash: file.hash.clone(),
            bytes: file.size
        }]
    );
    let other = store
        .add_file("b.md", b"# b", "flywheel", &limits())
        .unwrap();
    let theirs = post_of(store, "flywheel", other.id);
    assert!(store.remove_file(other.id, "owner").unwrap().removed);
    let _ = theirs;
}

fn post_of(store: &Store, sender: &str, file: i64) -> i64 {
    let id = post(store, sender);
    store.attach_files(id, &[file], sender).unwrap();
    id
}

#[test]
fn a_waiting_upload_is_read_only_by_its_uploader() {
    let world = world("waiting-read");
    let store = &world.store;
    let file = store
        .add_file("a.md", b"# a", "surveyor", &limits())
        .unwrap();
    assert!(store.readable_file(file.id, "surveyor").is_ok());
    assert_eq!(code(store.readable_file(file.id, "flywheel")), "missing");
}

#[test]
fn a_row_whose_bytes_are_gone_reads_missing() {
    let world = world("missing");
    let store = &world.store;
    let file = store
        .add_file("a.csv", b"a,b", "surveyor", &limits())
        .unwrap();
    post_of(store, "surveyor", file.id);
    std::fs::remove_file(store.files_dir().unwrap().join(&file.hash)).unwrap();
    assert!(store.file(file.id).unwrap().unwrap().missing);
    assert_eq!(code(store.readable_file(file.id, "surveyor")), "missing");
    assert_eq!(store.missing_hashes().unwrap(), vec![file.hash]);
}

#[test]
fn a_chunked_upload_is_checked_as_a_whole_upload_is() {
    let world = world("chunks");
    let store = &world.store;
    let bytes = picture_samples::png(100, 100);
    let id = store
        .begin_upload("p.html", bytes.len() as u64, "surveyor", &limits())
        .unwrap();
    // Out of order, or another's, is refused.
    assert_eq!(
        code(store.upload_chunk(id, "surveyor", 5, &bytes[..5], &limits())),
        "files"
    );
    assert_eq!(
        code(store.upload_chunk(id, "flywheel", 0, &bytes[..5], &limits())),
        "files"
    );
    store
        .upload_chunk(id, "surveyor", 0, &bytes[..5], &limits())
        .unwrap();
    store
        .upload_chunk(id, "surveyor", 5, &bytes[5..], &limits())
        .unwrap();
    let wrong = "0".repeat(64);
    assert_eq!(
        code(store.end_upload(id, "surveyor", &wrong, &limits())),
        "files"
    );
    let id = store
        .begin_upload("p.html", bytes.len() as u64, "surveyor", &limits())
        .unwrap();
    store
        .upload_chunk(id, "surveyor", 0, &bytes, &limits())
        .unwrap();
    let row = store
        .end_upload(id, "surveyor", &sha256_hex(&bytes), &limits())
        .unwrap();
    assert_eq!(row.kind, FileKind::Png);
    let part = store.read_file_part(row.id, "surveyor", 4, 4).unwrap();
    assert_eq!(part.bytes, &bytes[4..8]);
    // An upload over the size, and text with a NUL, are refused.
    let small = FileLimits {
        max_bytes: 3,
        ..limits()
    };
    assert_eq!(code(store.begin_upload("a", 4, "surveyor", &small)), "size");
    let id = store
        .begin_upload("a.txt", 3, "surveyor", &limits())
        .unwrap();
    store
        .upload_chunk(id, "surveyor", 0, b"a\0b", &limits())
        .unwrap();
    assert_eq!(
        code(store.end_upload(id, "surveyor", &sha256_hex(b"a\0b"), &limits())),
        "kind"
    );
    // One not ended within an hour is dropped.
    let id = store
        .begin_upload("late.txt", 1, "surveyor", &limits())
        .unwrap();
    world.clock.advance(Duration::from_secs(61 * 60));
    assert_eq!(
        code(store.upload_chunk(id, "surveyor", 0, b"x", &limits())),
        "files"
    );
    assert!(
        !store
            .files_dir()
            .unwrap()
            .join(".uploads")
            .join(id.to_string())
            .exists()
    );
}

#[test]
fn a_blocked_load_is_written_at_most_once_a_minute_for_a_file() {
    let world = world("blocked");
    let store = &world.store;
    let file = store
        .add_file("a.html", HTML, "surveyor", &limits())
        .unwrap();
    assert!(store.file_blocked(file.id, "evil.example").unwrap());
    assert!(!store.file_blocked(file.id, "other.example").unwrap());
    assert!(!store.file_blocked(999, "evil.example").unwrap());
    world.clock.advance(Duration::from_secs(61));
    assert!(store.file_blocked(file.id, "other.example").unwrap());
}

#[test]
fn sync_copies_new_hashes_and_removes_gone_ones() {
    let world = world("sync");
    let store = &world.store;
    let a = store.add_file("a.txt", b"a", "r", &limits()).unwrap();
    let live = store.files_dir().unwrap();
    let copy = world.dir.join("backup").join("files");
    sync_files(&live, &copy).unwrap();
    assert_eq!(std::fs::read(copy.join(&a.hash)).unwrap(), b"a");
    let b = store.add_file("b.txt", b"b", "r", &limits()).unwrap();
    std::fs::remove_file(live.join(&a.hash)).unwrap();
    sync_files(&live, &copy).unwrap();
    assert!(!copy.join(&a.hash).exists());
    assert!(copy.join(&b.hash).is_file());
}

#[test]
fn staged_uploads_count_against_the_total_and_the_floor_before_a_byte_is_written() {
    let world = world("staged");
    let store = &world.store;
    let total = FileLimits {
        max_total: 15,
        ..limits()
    };
    // Begun and never ended: the second begin sees the first's 10 bytes.
    let first = store.begin_upload("a.txt", 10, "r", &total).unwrap();
    assert_eq!(code(store.begin_upload("b.txt", 10, "r", &total)), "size");
    store
        .upload_chunk(first, "r", 0, b"0123456789", &total)
        .unwrap();
    // The floor: a chunk is refused when the disk has no room above it.
    let floor = FileLimits {
        floor_bytes: u64::MAX,
        ..limits()
    };
    assert_eq!(code(store.begin_upload("d.txt", 1, "r", &floor)), "size");
    let second = store.begin_upload("e.txt", 2, "r", &limits()).unwrap();
    assert_eq!(
        code(store.upload_chunk(second, "r", 0, b"x", &floor)),
        "size"
    );
    let staged = store
        .files_dir()
        .unwrap()
        .join(".uploads")
        .join(second.to_string());
    assert_eq!(std::fs::metadata(staged).unwrap().len(), 0);
}

#[test]
fn a_waiting_upload_past_its_hour_cannot_be_read_even_before_a_sweep() {
    let world = world("expired-read");
    let store = &world.store;
    let file = store
        .add_file("a.txt", b"a", "surveyor", &limits())
        .unwrap();
    store.readable_file(file.id, "surveyor").unwrap();
    world.clock.advance(Duration::from_secs(61 * 60));
    assert_eq!(code(store.readable_file(file.id, "surveyor")), "missing");
    assert_eq!(code(store.readable_file(file.id, "owner")), "missing");
    // On a post, no hour applies.
    let kept = store
        .add_file("b.txt", b"b", "surveyor", &limits())
        .unwrap();
    post_of(store, "surveyor", kept.id);
    world.clock.advance(Duration::from_secs(61 * 60));
    store.readable_file(kept.id, "surveyor").unwrap();
}

/// Two ends of the same room: an upload by the console counts what a role's
/// open upload has reserved, and the reverse.
#[test]
fn a_whole_upload_counts_what_an_open_upload_reserved() {
    let world = world("shared-room");
    let store = &world.store;
    let total = FileLimits {
        max_total: 15,
        ..limits()
    };
    let open = store.begin_upload("a.txt", 10, "r", &total).unwrap();
    // 10 + 10 > 15: the console's upload is refused while the role's is open.
    assert_eq!(
        code(store.add_file("b.txt", &[b'b'; 10], "owner", &total)),
        "size"
    );
    // The disk floor counts the bytes the open upload has still to write:
    // 1_000_000 - 10 unwritten - 10 new is under the floor, though
    // 1_000_000 - 10 new alone is not.
    FREE.with(|free| free.set(Some(1_000_000)));
    let tight = FileLimits {
        floor_bytes: 1_000_000 - 15,
        ..limits()
    };
    assert_eq!(
        code(store.add_file("c.txt", b"0123456789", "owner", &tight)),
        "size"
    );
    FREE.with(|free| free.set(None));
    // The upload that is ended is not counted against itself.
    store
        .upload_chunk(open, "r", 0, b"0123456789", &total)
        .unwrap();
    let row = store
        .end_upload(open, "r", &sha256_hex(b"0123456789"), &total)
        .unwrap();
    assert_eq!(row.size, 10);
    // Ended, it is a file: the total still holds it.
    assert_eq!(
        code(store.add_file("b.txt", &[b'b'; 10], "owner", &total)),
        "size"
    );
}

/// A connection of its own, as each request of `yardd` opens one; a store
/// is not `Send`, so each thread opens its own.
fn handle(db: &Path, clock: &Arc<FakeClock>) -> Store {
    Store::open(db, clock.clone()).unwrap()
}

#[test]
fn concurrent_begins_cannot_both_take_the_room_one_of_them_needs() {
    let world = world("begin-race");
    let (db, clock) = (world.dir.join("yard.db"), world.clock.clone());
    let total = FileLimits {
        max_total: 15,
        ..limits()
    };
    for round in 0..10 {
        let barrier = std::sync::Barrier::new(6);
        let taken: Vec<_> = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..6)
                .map(|_| {
                    scope.spawn(|| {
                        let store = handle(&db, &clock);
                        barrier.wait();
                        store.begin_upload("a.txt", 10, "r", &total)
                    })
                })
                .collect();
            jobs.into_iter().map(|job| job.join().unwrap()).collect()
        });
        let begun: Vec<i64> = taken
            .iter()
            .filter_map(|id| id.as_ref().ok())
            .copied()
            .collect();
        assert_eq!(begun.len(), 1, "round {round}: {taken:?}");
        // The one that began can send its chunk and end.
        let store = &world.store;
        store
            .upload_chunk(begun[0], "r", 0, b"0123456789", &total)
            .unwrap();
        let row = store
            .end_upload(begun[0], "r", &sha256_hex(b"0123456789"), &total)
            .unwrap();
        store.remove_file(row.id, "owner").unwrap();
        store.purge_files(true).unwrap();
    }
}

#[test]
fn concurrent_chunks_at_one_offset_append_once() {
    let world = world("chunk-race");
    let (db, clock) = (world.dir.join("yard.db"), world.clock.clone());
    for round in 0..10 {
        let id = world
            .store
            .begin_upload("a.txt", 10, "r", &limits())
            .unwrap();
        let barrier = std::sync::Barrier::new(6);
        let taken: Vec<_> = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..6)
                .map(|_| {
                    scope.spawn(|| {
                        let store = handle(&db, &clock);
                        barrier.wait();
                        store.upload_chunk(id, "r", 0, b"0123456789", &limits())
                    })
                })
                .collect();
            jobs.into_iter().map(|job| job.join().unwrap()).collect()
        });
        assert_eq!(
            taken.iter().filter(|taken| taken.is_ok()).count(),
            1,
            "round {round}"
        );
        let path = world
            .store
            .files_dir()
            .unwrap()
            .join(UPLOADS)
            .join(id.to_string());
        assert_eq!(std::fs::read(path).unwrap(), b"0123456789", "round {round}");
    }
}

#[test]
fn a_purge_never_deletes_the_bytes_of_an_upload_that_reuses_them() {
    let world = world("purge-race");
    let (db, clock) = (world.dir.join("yard.db"), world.clock.clone());
    let store = &world.store;
    let row = store.add_file("a.txt", b"reused", "r", &limits()).unwrap();
    store.remove_file(row.id, "owner").unwrap();
    let other = store.add_file("b.txt", b"other", "r", &limits()).unwrap();
    store.remove_file(other.id, "owner").unwrap();
    // At the boundary between the scan and the deletes the purge's thread
    // runs an upload of the bytes it is about to delete, on a connection of
    // its own that does not wait for a lock. Without the transaction that
    // holds the scan to the deletes, the upload completes here and the purge
    // then deletes its bytes; with it, the upload is refused as busy.
    let refused = std::rc::Rc::new(std::cell::RefCell::new(None));
    AFTER_SCAN.with(|hook| {
        let (db, clock, refused) = (db.clone(), clock.clone(), refused.clone());
        *hook.borrow_mut() = Some(Box::new(move || {
            let upload = handle(&db, &clock);
            upload.conn.busy_timeout(Duration::ZERO).unwrap();
            *refused.borrow_mut() = Some(upload.add_file("again.txt", b"reused", "r", &limits()));
        }));
    });
    let purged = store.purge_files(true).unwrap();
    AFTER_SCAN.with(|hook| *hook.borrow_mut() = None);
    assert_eq!(purged.hashes.len(), 2);
    let refused = refused.borrow_mut().take().expect("the hook ran");
    assert!(
        refused.is_err(),
        "an upload of the purge's bytes finished while it ran: {refused:?}"
    );
    // Retried after the purge, the upload stores the bytes again.
    let again = store
        .add_file("again.txt", b"reused", "r", &limits())
        .unwrap();
    assert!(!store.file(again.id).unwrap().unwrap().missing);
}

#[test]
fn an_id_is_never_given_twice() {
    let world = world("ids");
    let store = &world.store;
    let old = store
        .add_file("old.html", HTML, "surveyor", &limits())
        .unwrap();
    world.clock.advance(Duration::from_secs(61 * 60));
    let new = store
        .add_file("new.html", b"<p>new", "surveyor", &limits())
        .unwrap();
    assert_ne!(old.id, new.id);
    let post = post(store, "surveyor");
    assert_eq!(
        code(store.attach_files(post, &[old.id], "surveyor")),
        "files"
    );
    // The same for a role's open uploads.
    let first = store.begin_upload("a.txt", 1, "r", &limits()).unwrap();
    world.clock.advance(Duration::from_secs(61 * 60));
    let second = store.begin_upload("b.txt", 1, "r", &limits()).unwrap();
    assert_ne!(first, second);
    assert_eq!(
        code(store.upload_chunk(first, "r", 0, b"a", &limits())),
        "files"
    );
}

/// t-606: discarding a refused post's uploads drops their rows and the
/// bytes no other row uses, and leaves another's upload and a posted file.
#[test]
fn discard_uploads_drops_only_the_posts_own_waiting_uploads() {
    let world = world("discard");
    let store = &world.store;
    let shared = store
        .add_file("a.txt", b"same", "flywheel", &limits())
        .unwrap();
    let alone = store
        .add_file("b.txt", b"alone", "flywheel", &limits())
        .unwrap();
    let kept = store
        .add_file("c.txt", b"same", "flywheel", &limits())
        .unwrap();
    let theirs = store
        .add_file("d.txt", b"theirs", "surveyor", &limits())
        .unwrap();
    let posted = store
        .add_file("e.txt", b"posted", "flywheel", &limits())
        .unwrap();
    store
        .attach_files(post(store, "flywheel"), &[posted.id], "flywheel")
        .unwrap();
    let ids = [shared.id, alone.id, theirs.id, posted.id];
    store.discard_uploads(&ids, "flywheel").unwrap();
    assert!(store.file(shared.id).unwrap().is_none());
    assert!(store.file(alone.id).unwrap().is_none());
    let dir = store.files_dir().unwrap();
    assert!(!dir.join(&alone.hash).exists(), "unused bytes kept");
    assert!(dir.join(&kept.hash).is_file(), "shared bytes dropped");
    assert!(store.file(kept.id).unwrap().is_some());
    assert!(store.file(theirs.id).unwrap().is_some());
    assert!(store.file(posted.id).unwrap().unwrap().post.is_some());
}

#[test]
fn a_discard_never_deletes_the_bytes_of_an_upload_that_reuses_them() {
    let world = world("discard-race");
    let (db, clock) = (world.dir.join("yard.db"), world.clock.clone());
    let store = &world.store;
    let row = store.add_file("a.txt", b"reused", "r", &limits()).unwrap();
    // Between the second count and the unlink, an upload of the same bytes on
    // a connection that does not wait for a lock is refused as busy.
    let refused = std::rc::Rc::new(std::cell::RefCell::new(None));
    AFTER_SCAN.with(|hook| {
        let (db, clock, refused) = (db.clone(), clock.clone(), refused.clone());
        *hook.borrow_mut() = Some(Box::new(move || {
            let upload = handle(&db, &clock);
            upload.conn.busy_timeout(Duration::ZERO).unwrap();
            *refused.borrow_mut() = Some(upload.add_file("again.txt", b"reused", "r", &limits()));
        }));
    });
    store.discard_uploads(&[row.id], "r").unwrap();
    AFTER_SCAN.with(|hook| *hook.borrow_mut() = None);
    let refused = refused.borrow_mut().take().expect("the hook ran");
    assert!(
        refused.is_err(),
        "an upload finished during the unlink: {refused:?}"
    );
    let again = store
        .add_file("again.txt", b"reused", "r", &limits())
        .unwrap();
    assert!(!store.file(again.id).unwrap().unwrap().missing);
}

#[test]
fn an_upload_between_a_discards_transactions_keeps_its_bytes() {
    let world = world("discard-between");
    let (db, clock) = (world.dir.join("yard.db"), world.clock.clone());
    let store = &world.store;
    let row = store.add_file("a.txt", b"reused", "r", &limits()).unwrap();
    let uploaded = std::rc::Rc::new(std::cell::Cell::new(None));
    BETWEEN_DISCARDS.with(|hook| {
        let uploaded = uploaded.clone();
        *hook.borrow_mut() = Some(Box::new(move || {
            let upload = handle(&db, &clock);
            let again = upload.add_file("again.txt", b"reused", "r", &limits());
            uploaded.set(Some(again.unwrap().id));
        }));
    });
    store.discard_uploads(&[row.id], "r").unwrap();
    BETWEEN_DISCARDS.with(|hook| *hook.borrow_mut() = None);
    let id = uploaded.get().expect("the hook ran");
    assert!(store.file(row.id).unwrap().is_none());
    assert!(!store.file(id).unwrap().unwrap().missing);
}

/// t-606: discarding inside a transaction that then rolls back loses
/// nothing: the rows are back and the bytes are still on disk.
#[test]
fn discard_uploads_keeps_the_bytes_when_the_transaction_rolls_back() {
    let world = world("discard-rollback");
    let store = &world.store;
    let upload = store
        .add_file("a.txt", b"waiting", "flywheel", &limits())
        .unwrap();
    let refused: Result<(), StoreError> = store.joined(|| {
        store.discard_uploads(&[upload.id], "flywheel")?;
        Err(StoreError::BadSeen("rolled back".into()))
    });
    assert!(refused.is_err());
    assert!(store.file(upload.id).unwrap().is_some(), "row lost");
    let dir = store.files_dir().unwrap();
    assert!(dir.join(&upload.hash).is_file(), "bytes lost");
}
