//! The Mac's character palette, reached through the Objective-C runtime. The open panel is
//! Rune's (`Tx::open_file`, `Tx::open_files`), shown as a sheet and never run modally (t-827).

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};

/// Sends the application `orderFrontCharacterPalette:`, the Edit menu's Emoji & Symbols.
pub(crate) fn character_palette() {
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
