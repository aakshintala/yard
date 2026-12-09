//! Calls to Apple APIs (app.md, Where the code lives). The rest of the app is plain Rust.

use rune::{AppHandle, FileDialogOptions, Tx};

// A test answers Rune's scripted dialog in their place.
#[cfg(all(target_os = "ios", not(test)))]
mod ios;
#[cfg(all(target_os = "macos", not(test)))]
mod mac;

/// What the picker gave: the file's bytes, `None` when the owner cancelled, or why none came.
pub type Picked = Result<Option<Vec<u8>>, String>;

/// The largest file read from the open panel: far over what any photo needs, and under what
/// would strain the device's memory.
const MOST: u64 = 64 * 1024 * 1024;

/// The kinds of file `yardd` takes, by extension.
const KINDS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// Asks the owner for one picture: from the photo library on iPhone, from the open panel on the
/// Mac and, in a test or a run with no window, from Rune's scripted dialog. `done` runs with the
/// answer on a later frame.
pub fn pick_picture<S: 'static>(
    tx: &mut Tx,
    handle: Option<&AppHandle<S>>,
    done: fn(&mut S, Picked),
) {
    #[cfg(all(target_os = "ios", not(test)))]
    if let Some(handle) = handle {
        return ios::pick(handle.clone(), done);
    }
    #[cfg(all(target_os = "macos", not(test)))]
    if let Some(handle) = handle {
        let picked = mac::pick("Your picture", &KINDS);
        return handle.update(move |s, _| done(s, picked));
    }
    let _ = handle;
    let options = FileDialogOptions {
        title: "Your picture".into(),
        ..FileDialogOptions::new()
    }
    .filter("Pictures", &KINDS);
    tx.open_file(options, move |s: &mut S, answer, _: &mut Tx| {
        let picked = match answer {
            Ok(Some(path)) => read(&path),
            Ok(None) => Ok(None),
            Err(e) => Err(e.0),
        };
        done(s, picked);
    });
}

/// Where files to attach come from: the photo library or the Files picker on iPhone. On the Mac
/// both are the open panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    Photos,
    Files,
}

/// What the file pickers gave: each file's name and bytes, none when the owner cancelled, or why
/// one could not be read.
pub type PickedFiles = Result<Vec<(String, Vec<u8>)>, String>;

/// Asks the owner for up to `most` files to attach: from the photo library or the Files picker
/// on iPhone, from the open panel on the Mac and, in a test or a run with no window, from Rune's
/// scripted dialog. `done` runs with the answer on a later frame.
pub fn pick_files<S: 'static>(
    tx: &mut Tx,
    handle: Option<&AppHandle<S>>,
    from: From,
    most: usize,
    done: impl FnOnce(&mut S, PickedFiles, &mut Tx) + Send + 'static,
) {
    #[cfg(all(target_os = "ios", not(test)))]
    if let Some(handle) = handle {
        return ios::pick_files(handle.clone(), from, most, done);
    }
    #[cfg(all(target_os = "macos", not(test)))]
    if let Some(handle) = handle {
        let picked = mac::pick_files("Attach files").and_then(|paths| read_all(&paths, most));
        return handle.update(move |s, tx| done(s, picked, tx));
    }
    let _ = (handle, from);
    let options = FileDialogOptions {
        title: "Attach files".into(),
        ..FileDialogOptions::new()
    };
    tx.open_files(options, move |s: &mut S, answer, tx: &mut Tx| {
        let picked = match answer {
            Ok(Some(paths)) => read_all(&paths, most),
            Ok(None) => Ok(Vec::new()),
            Err(e) => Err(e.0),
        };
        done(s, picked, tx);
    });
}

/// The first `most` of `paths`, each read whole with its name.
pub fn read_all(paths: &[std::path::PathBuf], most: usize) -> PickedFiles {
    paths.iter().take(most).map(|p| read_file(p)).collect()
}

/// A file's name and bytes, unless it is over [`MOST`].
pub fn read_file(path: &std::path::Path) -> Result<(String, Vec<u8>), String> {
    let name = path
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MOST) {
        return Err(format!("Not attached: {name} is over 64 MB."));
    }
    std::fs::read(path)
        .map(|bytes| (name.clone(), bytes))
        .map_err(|e| format!("Could not read {name}: {e}"))
}

/// Opens `url` in the system's browser. A test reads the request instead.
pub fn open_url(tx: &mut Tx, url: &str) {
    let _ = tx.open_url(url);
}

fn read(path: &std::path::Path) -> Picked {
    let large = std::fs::metadata(path).is_ok_and(|m| m.len() > MOST);
    if large {
        return Err("Not sent: that file is too large to be a picture.".into());
    }
    std::fs::read(path)
        .map(Some)
        .map_err(|e| format!("Could not read that file: {e}"))
}
