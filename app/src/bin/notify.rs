//! `yard-notify`: the iPhone's notification service extension (app.md, Encrypted notifications).
//! iOS runs it for each notification sent with `mutable-content`; it opens the `ct` and `enc`
//! `yardd` sealed to this device's key (`push_key::open`), shows the thread's title as the body
//! and adds the card's id to the user info as `card_id`, for the buttons. When nothing opens (no
//! key kept, an old subscription, a failed decryption) the notification is shown as it came, the
//! role-only line.
//!
//! It is its own binary inside the app's bundle (`PlugIns/YardNotify.appex`, built by
//! `install.py`), so it links none of Rune and stays far under the system's memory limit for an
//! extension. Its principal class is registered at run time, before `NSExtensionMain` looks it up
//! by the name the extension's Info.plist gives. The Mac has no extension yet (D-1123-1): off the
//! iPhone this binary does nothing.

#![cfg_attr(target_os = "ios", no_main)]

// The extension only opens; making and keeping the key is the app's.
#[cfg(target_os = "ios")]
#[path = "../push_key.rs"]
#[allow(dead_code)]
mod push_key;

#[cfg(target_os = "ios")]
#[path = "../platform/keychain.rs"]
mod keychain;

#[cfg(target_os = "ios")]
mod extension {
    use std::ffi::{c_char, c_int};

    use block2::Block;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
    use objc2::{msg_send, sel};
    use objc2_foundation::NSString;

    use crate::keychain::Keychain;
    use crate::push_key;

    /// The principal class, as the extension's Info.plist names it (`install.py`, `PRINCIPAL`).
    const PRINCIPAL: &std::ffi::CStr = c"YardNotificationService";

    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {
        fn NSExtensionMain(argc: c_int, argv: *mut *mut c_char) -> c_int;
    }

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    #[unsafe(no_mangle)]
    extern "C" fn main(argc: c_int, argv: *mut *mut c_char) -> c_int {
        register();
        // SAFETY: the arguments are the process's own, as `main` was given them.
        unsafe { NSExtensionMain(argc, argv) }
    }

    /// Registers the principal class, a `UNNotificationServiceExtension` whose
    /// `didReceiveNotificationRequest:withContentHandler:` is [`did_receive`].
    fn register() {
        let Some(base) = AnyClass::get(c"UNNotificationServiceExtension") else {
            return;
        };
        let Some(mut class) = ClassBuilder::new(PRINCIPAL, base) else {
            return;
        };
        // SAFETY: the function's types are the method's: an object, a block taking the content.
        unsafe {
            class.add_method(
                sel!(didReceiveNotificationRequest:withContentHandler:),
                did_receive as extern "C-unwind" fn(_, _, _, _),
            );
        }
        class.register();
    }

    extern "C-unwind" fn did_receive(
        _this: &AnyObject,
        _cmd: Sel,
        request: &AnyObject,
        handler: &Block<dyn Fn(*mut AnyObject)>,
    ) {
        // SAFETY: a notification request has its content; `mutableCopy` gives a
        // UNMutableNotificationContent, owned here.
        let content: Retained<AnyObject> = unsafe {
            let content: Retained<AnyObject> = msg_send![request, content];
            msg_send![&*content, mutableCopy]
        };
        show(&content);
        handler.call((Retained::as_ptr(&content).cast_mut(),));
    }

    /// Puts what was sealed into `content`, a UNMutableNotificationContent, or leaves it alone.
    fn show(content: &AnyObject) {
        // SAFETY: `userInfo` gives the notification's dictionary.
        let info: Option<Retained<AnyObject>> = unsafe { msg_send![content, userInfo] };
        let Some(info) = info else { return };
        let (ct, enc) = (string(&info, "ct"), string(&info, "enc"));
        let Some(sealed) = push_key::open(ct.as_deref(), enc.as_deref(), &Keychain) else {
            return;
        };
        let body = NSString::from_str(&sealed.title);
        // SAFETY: `setBody:` takes an NSString; `dictionaryWithDictionary:` copies the user info
        // into a mutable dictionary, which takes a string for a string key, and `setUserInfo:`
        // takes it.
        unsafe {
            let _: () = msg_send![content, setBody: &*body];
            if let (Some(card), Some(class)) =
                (sealed.card_id, AnyClass::get(c"NSMutableDictionary"))
            {
                let all: Retained<AnyObject> = msg_send![class, dictionaryWithDictionary: &*info];
                let (card, key) = (NSString::from_str(&card), NSString::from_str("card_id"));
                let _: () = msg_send![&*all, setObject: &*card, forKey: &*key];
                let _: () = msg_send![content, setUserInfo: &*all];
            }
        }
    }

    /// The string under `key` in the user info `info`; `None` when it is missing or not a string.
    fn string(info: &AnyObject, key: &str) -> Option<String> {
        let key = NSString::from_str(key);
        // SAFETY: `objectForKey:` gives the value or nil.
        let value: Option<Retained<AnyObject>> = unsafe { msg_send![info, objectForKey: &*key] };
        Some(value?.downcast::<NSString>().ok()?.to_string())
    }
}

#[cfg(not(target_os = "ios"))]
fn main() {
    eprintln!("yard-notify is the iPhone's notification extension; it runs only there");
    std::process::exit(1);
}
