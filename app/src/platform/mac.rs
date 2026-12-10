//! The Mac's open panel, for one picture or for files to attach: AppKit's `NSOpenPanel`, run modally and reached
//! through the Objective-C runtime.

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSArray, NSString, NSURL};

use super::Picked;

/// `NSModalResponseOK`.
const OK: isize = 1;

/// Runs the open panel on the main thread and gives what was picked. The extensions limit what
/// can be picked.
pub fn pick(title: &str, extensions: &[&str]) -> Picked {
    let Some(class) = AnyClass::get(c"NSOpenPanel") else {
        return Err("The open panel could not open".into());
    };
    // SAFETY: called on the main thread from a press; the selectors are NSOpenPanel's, with the
    // types its header gives.
    let path = unsafe {
        let panel: Option<Retained<AnyObject>> = msg_send![class, openPanel];
        let Some(panel) = panel else {
            return Err("The open panel could not open".into());
        };
        let title = NSString::from_str(title);
        let types: Vec<Retained<NSString>> =
            extensions.iter().map(|e| NSString::from_str(e)).collect();
        let types = NSArray::from_retained_slice(&types);
        let _: () = msg_send![&*panel, setMessage: &*title];
        let _: () = msg_send![&*panel, setCanChooseFiles: true];
        let _: () = msg_send![&*panel, setCanChooseDirectories: false];
        let _: () = msg_send![&*panel, setAllowsMultipleSelection: false];
        let _: () = msg_send![&*panel, setAllowedFileTypes: &*types];
        let answer: isize = msg_send![&*panel, runModal];
        if answer != OK {
            return Ok(None);
        }
        let url: Option<Retained<NSURL>> = msg_send![&*panel, URL];
        url.and_then(|u| u.path())
    };
    match path {
        Some(path) => super::read(std::path::Path::new(&path.to_string())),
        None => Ok(None),
    }
}

/// Runs the open panel for any number of files of any kind and gives their paths, none when
/// the owner cancelled.
pub fn pick_files(title: &str) -> Result<Vec<std::path::PathBuf>, String> {
    let Some(class) = AnyClass::get(c"NSOpenPanel") else {
        return Err("The open panel could not open".into());
    };
    // SAFETY: as in `pick`.
    unsafe {
        let panel: Option<Retained<AnyObject>> = msg_send![class, openPanel];
        let Some(panel) = panel else {
            return Err("The open panel could not open".into());
        };
        let title = NSString::from_str(title);
        let _: () = msg_send![&*panel, setMessage: &*title];
        let _: () = msg_send![&*panel, setCanChooseFiles: true];
        let _: () = msg_send![&*panel, setCanChooseDirectories: false];
        let _: () = msg_send![&*panel, setAllowsMultipleSelection: true];
        let answer: isize = msg_send![&*panel, runModal];
        if answer != OK {
            return Ok(Vec::new());
        }
        let urls: Option<Retained<NSArray<NSURL>>> = msg_send![&*panel, URLs];
        Ok(urls
            .map(|urls| {
                urls.iter()
                    .filter_map(|u| u.path())
                    .map(|p| std::path::PathBuf::from(p.to_string()))
                    .collect()
            })
            .unwrap_or_default())
    }
}
