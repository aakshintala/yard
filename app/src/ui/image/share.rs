//! The Share button of a full-size image (t-1515): the image's original file, written to the
//! app's temporary directory under its cleaned name and handed to the system's share sheet with
//! `Share::file`. Each share gets a folder of its own, so two images with one name never
//! overwrite each other and the file keeps its name in the sheet. A sheet closed with nothing
//! chosen, or a share that failed, deletes its folder at once; one that a service was chosen for
//! is kept, since the service may still read it. At each start the folders more than a day old
//! go, and newer ones stay: a mail draft can outlive a restart.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rune::{Share, ShareResult, Tx};

use crate::ui::{State, attach};

/// How long a shared folder is kept across starts.
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);

/// The key of the Share button, which the sheet anchors to.
const ANCHOR: &str = "image-share";

#[cfg(test)]
thread_local! {
    /// The files handed to the sheet, which tests read: the sheet itself is the platform's.
    static SHARED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The directory shares are written in: the app's own, under the system's temporary directory.
fn dir() -> PathBuf {
    std::env::temp_dir().join("yard-shares")
}

/// Deletes the shared folders that are more than a day old, as the app starts. A folder that
/// cannot be deleted is skipped and tried at the next start; nothing here fails the start.
pub fn sweep_at_start() {
    // A browser has no temporary directory, and asking for one panics.
    if cfg!(target_arch = "wasm32") {
        return;
    }
    sweep(&dir(), SystemTime::now());
}

/// Deletes the entries of `dir` last changed more than [`KEEP`] before `now`.
pub fn sweep(dir: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > KEEP);
        if old {
            let _ = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        }
    }
}

/// The Share button's press: shares image `id` of `origin` if it is read at full size. Shares
/// nothing while it reads, or when it failed or is not the one shown.
pub(super) fn press(st: &mut State, origin: &str, id: u64, name: &str, tx: &mut Tx) {
    let Some(bytes) = super::full_bytes(origin, id) else {
        return;
    };
    share(st, &dir(), name, &bytes, tx);
}

/// [`press`] for a role's picture, `title` its display name.
pub(super) fn press_face(st: &mut State, origin: &str, face: &super::face::Face, title: &str, tx: &mut Tx) {
    let Some(bytes) = super::face::bytes(origin, face) else {
        return;
    };
    share(st, &dir(), &super::face::file_name(title, &bytes), &bytes, tx);
}

/// Writes `bytes` as `name` in a folder of its own under `dir` and opens the sheet on it. A write
/// that fails shows the notice and opens no sheet.
fn share(st: &mut State, dir: &Path, name: &str, bytes: &[u8], tx: &mut Tx) {
    let folder = match write(dir, name, bytes) {
        Ok(folder) => folder,
        Err(_) => {
            attach::notice(st, notice_line(name), tx);
            return;
        }
    };
    let file = folder.join(cleaned(name));
    #[cfg(test)]
    SHARED.with(|s| s.borrow_mut().push(file.clone()));
    let name = name.to_owned();
    tx.share(
        Share::new().file(file),
        ANCHOR,
        move |st: &mut State, result: ShareResult, tx: &mut Tx| done(st, &folder, &name, result, tx),
    );
}

/// The sheet's result: a service chosen keeps the folder; a sheet closed with nothing chosen, or
/// a share that failed, deletes it, and a failed share says so.
fn done(st: &mut State, folder: &Path, name: &str, result: ShareResult, tx: &mut Tx) {
    match result {
        Ok(Some(_)) => {}
        Ok(None) => discard(folder),
        Err(_) => {
            discard(folder);
            attach::notice(st, notice_line(name), tx);
        }
    }
}

fn discard(folder: &Path) {
    let _ = fs::remove_dir_all(folder);
}

fn notice_line(name: &str) -> String {
    format!("Couldn't share {name}")
}

/// Writes `bytes` as `name` in a new folder under `dir`, and returns the folder. The folder is
/// removed again when the write fails.
fn write(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(dir)?;
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let folder = dir.join(format!("{}-{nanos}-{seq}", std::process::id()));
    fs::create_dir(&folder)?;
    let written = fs::File::create_new(folder.join(cleaned(name))).and_then(|mut f| f.write_all(bytes));
    if let Err(e) = written {
        discard(&folder);
        return Err(e);
    }
    Ok(folder)
}

/// `name` as a file name the sheet shows: its path separators and NULs become `_`, and a name
/// with nothing left is `image`.
fn cleaned(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | '\0') { '_' } else { c })
        .collect();
    if s.trim().is_empty() || s == "." || s == ".." { "image".to_owned() } else { s }
}

#[cfg(test)]
pub(crate) fn shared() -> Vec<PathBuf> {
    SHARED.with(|s| s.borrow().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::thread::tests::{image_open, opened, with_files};
    use crate::ui_tests::{KEPT, PHONE, has, read, tap, until};
    use rune::{Runtime, ShareError};
    use std::sync::Arc;

    fn bytes() -> Vec<u8> {
        crate::pictures::tests::picture(1600, 800, false, ::image::ImageFormat::Png)
    }

    /// A scratch directory of this test's own, emptied first.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yard-share-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn open_wide() -> Runtime<State> {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, PHONE, 500);
        image_open(&mut rt);
        rt
    }

    fn notice(rt: &mut Runtime<State>) -> Option<String> {
        read(rt, |st| st.notice.as_ref().map(|(line, _)| line.clone()))
    }

    /// Takes the share sheet the runtime was asked to show, answers it with `result` as the
    /// platform would, and runs the frame that delivers the answer to the sheet's callback. Returns
    /// the files the sheet was given.
    fn answer(rt: &mut Runtime<State>, result: ShareResult) -> Vec<PathBuf> {
        let shown = rt.core_mut().take_share(Arc::new(|| {})).expect("a share sheet was asked for");
        let files = shown.share.files.clone();
        shown.reply.send(result);
        rt.frame(1.0 / 60.0);
        files
    }

    #[test]
    fn a_loaded_picture_shares_a_file_with_its_name_and_its_bytes() {
        let mut rt = open_wide();
        tap(&mut rt, "image-share");
        // A service chosen keeps the file, so the bytes can be read after the callback ran.
        let files = answer(&mut rt, Ok(Some("Mail".into())));
        let [file] = files.as_slice() else {
            panic!("one file shared, got {files:?}");
        };
        assert_eq!(file.file_name().and_then(|n| n.to_str()), Some("wide.png"));
        assert_eq!(fs::read(file).unwrap(), bytes());
    }

    #[test]
    fn a_picture_still_loading_or_not_shown_shares_nothing() {
        let mut rt = open_wide();
        // Loading: the picture is let go of, so the one shown has no bytes.
        rt.update(|_, _| crate::ui::image::drop_full());
        rt.update(|st, tx| press(st, KEPT, 7, "wide.png", tx));
        // Not the picture shown: another image's id.
        rt.update(|st, tx| press(st, KEPT, 11, "a.png", tx));
        assert!(shared().is_empty(), "{:?}", shared());
    }

    #[test]
    fn a_failed_or_missing_picture_has_no_share_button_and_shares_nothing() {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, PHONE, 500);
        // b.png has no bytes, so its read fails.
        tap(&mut rt, "file-12");
        until(&mut rt, |st| matches!(st.top(), crate::ui::Screen::Image(i) if crate::ui::image::full_failed(&i.origin, i.id)));
        assert!(!has(&rt, "image-share"), "a failed picture has no Share");
        rt.update(|st, tx| press(st, KEPT, 12, "b.png", tx));
        // A removed file (9) has no picture to share.
        rt.update(|st, tx| press(st, KEPT, 9, "old.txt", tx));
        assert!(shared().is_empty(), "{:?}", shared());
    }

    #[test]
    fn a_sheet_closed_with_nothing_chosen_deletes_the_file() {
        let dir = scratch("closed");
        let mut rt = open_wide();
        rt.update(|st, tx| share(st, &dir, "wide.png", &bytes(), tx));
        let file = shared().pop().unwrap();
        assert!(file.exists());
        answer(&mut rt, Ok(None));
        assert!(!file.exists());
    }

    #[test]
    fn a_sheet_with_a_service_chosen_keeps_the_file() {
        let dir = scratch("chosen");
        let mut rt = open_wide();
        rt.update(|st, tx| share(st, &dir, "wide.png", &bytes(), tx));
        let file = shared().pop().unwrap();
        answer(&mut rt, Ok(Some("Mail".into())));
        assert!(file.exists(), "a service may still read it");
    }

    #[test]
    fn a_share_that_fails_deletes_the_file_and_says_so() {
        let dir = scratch("failed");
        let mut rt = open_wide();
        rt.update(|st, tx| share(st, &dir, "wide.png", &bytes(), tx));
        let file = shared().pop().unwrap();
        answer(&mut rt, Err(ShareError::Failed("no sheet".into())));
        assert!(!file.exists());
        assert_eq!(notice(&mut rt).as_deref(), Some("Couldn't share wide.png"));
    }

    #[test]
    fn a_write_that_fails_shows_the_toast_and_opens_no_sheet() {
        // The directory is a file, so no folder can be made in it.
        let blocker = scratch("blocked");
        fs::write(&blocker, b"not a directory").unwrap();
        let before = shared().len();
        let mut rt = open_wide();
        rt.update(|st, tx| share(st, &blocker, "wide.png", &bytes(), tx));
        assert_eq!(shared().len(), before, "no sheet opened");
        assert_eq!(notice(&mut rt).as_deref(), Some("Couldn't share wide.png"));
        let _ = fs::remove_file(&blocker);
    }

    #[test]
    fn two_pictures_with_one_name_do_not_overwrite_each_other() {
        let dir = scratch("twins");
        let mut rt = open_wide();
        rt.update(|st, tx| share(st, &dir, "wide.png", &bytes(), tx));
        rt.update(|st, tx| share(st, &dir, "wide.png", b"other", tx));
        let mut all = shared();
        let [a, b] = <[PathBuf; 2]>::try_from(all.split_off(all.len() - 2)).unwrap();
        assert_ne!(a, b);
        assert_eq!(fs::read(&a).unwrap(), bytes());
        assert_eq!(fs::read(&b).unwrap(), b"other");
    }

    #[test]
    fn a_start_deletes_a_day_old_share_and_keeps_a_recent_one() {
        let dir = scratch("start");
        let now = SystemTime::now();
        let old = dir.join("old");
        let recent = dir.join("recent");
        for folder in [&old, &recent] {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("wide.png"), bytes()).unwrap();
        }
        let day_and_an_hour = now - Duration::from_secs(25 * 60 * 60);
        fs::File::open(&old).unwrap().set_modified(day_and_an_hour).unwrap();
        fs::File::open(&recent).unwrap().set_modified(now - Duration::from_secs(60 * 60)).unwrap();
        sweep(&dir, now);
        assert!(!old.exists(), "25 hours old: deleted");
        assert!(recent.join("wide.png").exists(), "1 hour old: kept");
    }
}
