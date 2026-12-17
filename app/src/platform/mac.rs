//! The Mac's open panel, for one picture or for files to attach: AppKit's `NSOpenPanel`, shown
//! with `beginWithCompletionHandler:` and reached through the Objective-C runtime. It is never
//! run modally (`runModal`): when AppKit's panel service fails, a modal run stays blocked on the
//! main thread and the app hangs (t-827), where a shown panel leaves the event loop running.

use std::sync::Mutex;

use block2::RcBlock;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSArray, NSString, NSURL};

use super::Picked;

/// `NSModalResponseOK`.
const OK: isize = 1;

/// A new open panel with `title` as its message, and whether it takes several files.
///
/// SAFETY: call on the main thread; the selectors are NSOpenPanel's, with the types its header
/// gives.
unsafe fn panel(title: &str, multiple: bool) -> Result<Retained<AnyObject>, String> {
    let Some(class) = AnyClass::get(c"NSOpenPanel") else {
        return Err("The open panel could not open".into());
    };
    unsafe {
        let panel: Option<Retained<AnyObject>> = msg_send![class, openPanel];
        let Some(panel) = panel else {
            return Err("The open panel could not open".into());
        };
        let title = NSString::from_str(title);
        let _: () = msg_send![&*panel, setMessage: &*title];
        let _: () = msg_send![&*panel, setCanChooseFiles: true];
        let _: () = msg_send![&*panel, setCanChooseDirectories: false];
        let _: () = msg_send![&*panel, setAllowsMultipleSelection: multiple];
        Ok(panel)
    }
}

/// Shows `panel` and runs `done` once, on the main thread, with the paths chosen: none when the
/// owner cancelled. The panel is kept alive by the completion block until it answers. If the
/// panel service fails, the app keeps running; `done` runs only when AppKit answers.
///
/// SAFETY: call on the main thread, with a panel from [`panel`].
unsafe fn show(panel: Retained<AnyObject>, done: impl FnOnce(Vec<std::path::PathBuf>) + 'static) {
    let done = Mutex::new(Some(done));
    let held = panel.clone();
    let block = RcBlock::new(move |answer: isize| {
        let Some(done) = done.lock().ok().and_then(|mut d| d.take()) else {
            return;
        };
        if answer != OK {
            return done(Vec::new());
        }
        // SAFETY: `URLs` is NSOpenPanel's, answering an NSArray of NSURL.
        let urls: Option<Retained<NSArray<NSURL>>> = unsafe { msg_send![&*held, URLs] };
        done(
            urls.map(|urls| {
                urls.iter()
                    .filter_map(|u| u.path())
                    .map(|p| std::path::PathBuf::from(p.to_string()))
                    .collect()
            })
            .unwrap_or_default(),
        );
    });
    // SAFETY: as the caller promises; the block is copied by AppKit for as long as it needs it.
    unsafe {
        let _: () = msg_send![&*panel, beginWithCompletionHandler: &*block];
    }
}

/// Shows the open panel for one picture and runs `done` with what was picked. The extensions
/// limit what can be picked.
pub fn pick(title: &str, extensions: &[&str], done: impl FnOnce(Picked) + 'static) {
    // SAFETY: called on the main thread from a press.
    unsafe {
        let panel = match panel(title, false) {
            Ok(panel) => panel,
            Err(e) => return done(Err(e)),
        };
        let types: Vec<Retained<NSString>> =
            extensions.iter().map(|e| NSString::from_str(e)).collect();
        let types = NSArray::from_retained_slice(&types);
        let _: () = msg_send![&*panel, setAllowedFileTypes: &*types];
        show(panel, move |paths| {
            done(match paths.first() {
                Some(path) => super::read(path),
                None => Ok(None),
            })
        });
    }
}

/// Shows the open panel for any number of files of any kind and runs `done` with their paths,
/// none when the owner cancelled.
pub fn pick_files(
    title: &str,
    done: impl FnOnce(Result<Vec<std::path::PathBuf>, String>) + 'static,
) {
    // SAFETY: as in `pick`.
    unsafe {
        match panel(title, true) {
            Ok(panel) => show(panel, move |paths| done(Ok(paths))),
            Err(e) => done(Err(e)),
        }
    }
}

/// Sends the application `orderFrontCharacterPalette:`, the Edit menu's Emoji & Symbols.
pub fn character_palette() {
    let Some(class) = AnyClass::get(c"NSApplication") else {
        return;
    };
    // SAFETY: `sharedApplication` returns the app's one NSApplication, and
    // `orderFrontCharacterPalette:` takes any sender, here none.
    unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![class, sharedApplication];
        if let Some(app) = app {
            let none: Option<&AnyObject> = None;
            let _: () = msg_send![&*app, orderFrontCharacterPalette: none];
        }
    }
}
