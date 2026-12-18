//! Calls to Apple APIs (app.md, Where the code lives). The rest of the app is plain Rust.
//!
//! Here and under `src/platform/`: the one-image picker and the files picker (the photo library or
//! the Files picker on iPhone, the open panel on the Mac), opening a page in the browser, and the
//! passkey prompts, signing and making one (`passkey.rs`). Tests answer Rune's scripted dialog and
//! a fake passkey (`fixtures::Passkeys`). Notifications and the push address are `notify.rs`.

use std::sync::Arc;

use rune::{AppHandle, FileDialogOptions, Tx};
use serde_json::Value;

// A test answers Rune's scripted dialog in their place.
#[cfg(all(target_os = "ios", not(test)))]
mod ios;
#[cfg(all(target_os = "macos", not(test)))]
mod mac;
// A test sets a fake passkey in its place.
pub mod notify;
#[cfg(all(any(target_os = "macos", target_os = "ios"), not(test)))]
mod passkey;

/// Why the device gave no passkey assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasskeyError {
    /// The owner closed the device's prompt.
    Cancelled,
    /// The device could not ask, or failed; the words say how.
    Failed(String),
}

/// The device's passkey. Given the WebAuthn request options `yardd` sends (the `publicKey`
/// object), it asks the owner for their face, finger or PIN and gives the assertion as the page's
/// `PublicKeyCredential.toJSON()` does. It blocks until the owner answers: call it off the UI
/// thread.
pub trait Passkey: Send + Sync {
    fn get(&self, options: &Value) -> Result<Value, PasskeyError>;
    /// Makes a new passkey on this device from the WebAuthn creation options `yardd` sends (its
    /// `publicKey` object) and gives it as the page's `PublicKeyCredential.toJSON()` does. It
    /// blocks as [`Passkey::get`] does.
    fn create(&self, options: &Value) -> Result<Value, PasskeyError>;
}

/// A device with no passkey: Linux, and a run with no window.
pub struct NoPasskey;

impl Passkey for NoPasskey {
    fn get(&self, _options: &Value) -> Result<Value, PasskeyError> {
        Err(PasskeyError::Failed(
            "this device cannot use a passkey".into(),
        ))
    }

    fn create(&self, options: &Value) -> Result<Value, PasskeyError> {
        self.get(options)
    }
}

/// The passkey of this device: AuthenticationServices on the Mac and the iPhone, reached on the
/// UI thread through `handle`, and [`NoPasskey`] elsewhere, under test and with no window.
pub fn passkey<S: 'static>(handle: Option<&AppHandle<S>>) -> Arc<dyn Passkey> {
    #[cfg(all(any(target_os = "macos", target_os = "ios"), not(test)))]
    if let Some(handle) = handle {
        return Arc::new(passkey::Device::new(handle.clone()));
    }
    let _ = handle;
    Arc::new(NoPasskey)
}

/// Shows `n` on the app's Dock icon or the iPhone's home screen icon, or nothing for 0. A no-op
/// elsewhere and under test. The iPhone's goes through `rune-notify`, which sets it there only.
pub fn set_badge(n: u32) {
    #[cfg(all(target_os = "macos", not(test)))]
    let _ = rune::taskbar::set_app_badge((n > 0).then_some(n));
    #[cfg(all(target_os = "ios", not(test)))]
    let _ = rune_notify::set_badge(n);
    #[cfg(test)]
    BADGES.with(|b| b.borrow_mut().push(n));
    let _ = n;
}

#[cfg(test)]
thread_local! {
    static BADGES: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Test only: each count [`set_badge`] was given on this thread, in turn.
#[cfg(test)]
pub fn badges() -> Vec<u32> {
    BADGES.with(|b| b.borrow().clone())
}

/// Opens the system's character picker, the one Control-Command-Space opens, at the caret of the
/// focused field. A no-op off the Mac; under test, counted.
pub fn character_palette() {
    #[cfg(all(target_os = "macos", not(test)))]
    mac::character_palette();
    #[cfg(test)]
    PALETTES.with(|p| p.set(p.get() + 1));
}

#[cfg(test)]
thread_local! {
    static PALETTES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Test only: how many times [`character_palette`] was asked for on this thread.
#[cfg(test)]
pub fn palettes() -> u32 {
    PALETTES.with(|p| p.get())
}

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
        let handle = handle.clone();
        return mac::pick("Your picture", &KINDS, move |picked| {
            handle.update(move |s, _| done(s, picked));
        });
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

#[cfg(test)]
thread_local! {
    /// The source the last picker of this test thread was asked for.
    pub static LAST_PICK: std::cell::Cell<Option<From>> = const { std::cell::Cell::new(None) };
}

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
        let handle = handle.clone();
        return mac::pick_files("Attach files", move |paths| {
            let picked = paths.and_then(|paths| read_all(&paths, most));
            handle.update(move |s, tx| done(s, picked, tx));
        });
    }
    let _ = handle;
    #[cfg(test)]
    LAST_PICK.with(|l| l.set(Some(from)));
    let _ = from;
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

/// All of `paths`, each read whole, when there are at most `most`: a picker that cannot be
/// limited may give more, and none is read then, so that a long pick does not fill the device's
/// memory before the limit is looked at.
pub fn read_within(paths: &[std::path::PathBuf], most: usize) -> PickedFiles {
    if paths.len() > most {
        return Err(format!("Not attached: only {most} more can go on a post."));
    }
    read_all(paths, most)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_over_the_room_left_is_refused_before_any_file_is_read() {
        // None of these exist: a read would say so, so the refusal is not a read's.
        let paths: Vec<_> = (0..3)
            .map(|n| std::path::PathBuf::from(format!("/none/{n}")))
            .collect();
        assert_eq!(
            read_within(&paths, 2),
            Err("Not attached: only 2 more can go on a post.".into())
        );
        assert!(
            read_within(&paths, 3)
                .unwrap_err()
                .starts_with("Could not read")
        );
    }
}
