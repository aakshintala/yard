//! Calls to Apple APIs (app.md, Where the code lives). The rest of the app is plain Rust.

use std::sync::Arc;

use rune::{AppHandle, FileDialogOptions, Tx};
use serde_json::Value;

// A test answers Rune's scripted dialog in their place.
#[cfg(all(target_os = "ios", not(test)))]
mod ios;
#[cfg(all(target_os = "macos", not(test)))]
mod mac;
// A test sets a fake passkey in its place.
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
}

/// A device with no passkey: Linux, and a run with no window.
pub struct NoPasskey;

impl Passkey for NoPasskey {
    fn get(&self, _options: &Value) -> Result<Value, PasskeyError> {
        Err(PasskeyError::Failed(
            "this device cannot use a passkey".into(),
        ))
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

fn read(path: &std::path::Path) -> Picked {
    let large = std::fs::metadata(path).is_ok_and(|m| m.len() > MOST);
    if large {
        return Err("Not sent: that file is too large to be a picture.".into());
    }
    std::fs::read(path)
        .map(Some)
        .map_err(|e| format!("Could not read that file: {e}"))
}
