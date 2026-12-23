//! `yard-notify`: the notification service extension, the Mac's and the iPhone's (app.md, Encrypted
//! notifications). The system runs it for each notification sent with `mutable-content`; it opens the `ct` and `enc`
//! `yardd` sealed to this device's key (`push_key::open`), shows the thread's title as the
//! subtitle and the start of the message as the body (with nothing to start from, as
//! `push_key::present` says) and adds the card's id and the console's origin to the user info as `card_id` and `origin`.
//! When nothing opens (no key kept, an old subscription, a failed decryption) the notification is
//! shown as it came, the role-only line.
//!
//! It is its own binary inside the app's bundle (`YardNotify.appex` in the app's PlugIns, built by
//! `install.py`), so it links none of Rune and stays far under the system's memory limit for an
//! extension. Its principal class is registered at run time, before `NSExtensionMain` looks it up
//! by the name the extension's Info.plist gives. Off Apple's systems this binary does nothing.

#![cfg_attr(all(any(target_os = "macos", target_os = "ios"), not(test)), no_main)]

// The extension only opens; making and keeping the key is the app's. Its tests, on a Mac, stand in
// their own store for the Keychain.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[path = "../push_key.rs"]
#[allow(dead_code)]
mod push_key;

#[cfg(all(any(target_os = "macos", target_os = "ios"), not(test)))]
#[path = "../platform/keychain.rs"]
mod keychain;

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod extension {
    use std::ffi::{CStr, c_char, c_int};

    use block2::Block;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
    use objc2::{msg_send, sel};
    use objc2_foundation::NSString;

    use crate::push_key::{self, Content, Store};

    /// The principal class, as the extension's Info.plist names it (`install.py`, `PRINCIPAL`).
    const PRINCIPAL: &CStr = c"YardNotificationService";

    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {
        #[cfg_attr(test, allow(dead_code))]
        fn NSExtensionMain(argc: c_int, argv: *mut *mut c_char) -> c_int;
    }

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    #[cfg(not(test))]
    #[unsafe(no_mangle)]
    extern "C" fn main(argc: c_int, argv: *mut *mut c_char) -> c_int {
        register();
        // SAFETY: the arguments are the process's own, as `main` was given them.
        unsafe { NSExtensionMain(argc, argv) }
    }

    /// Registers the principal class, a `UNNotificationServiceExtension` whose
    /// `didReceiveNotificationRequest:withContentHandler:` is [`did_receive`]. Once only: a class
    /// is registered under its name a single time.
    pub fn register() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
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
        });
    }

    /// The key's store: the Keychain; in a test, the one the test set on its own thread.
    fn with_store<R>(f: impl FnOnce(&dyn Store) -> R) -> R {
        #[cfg(not(test))]
        return f(&crate::keychain::Keychain);
        #[cfg(test)]
        return STORE.with(|s| f(s.borrow().as_deref().expect("the test sets a store")));
    }

    #[cfg(test)]
    thread_local! {
        pub static STORE: std::cell::RefCell<Option<Box<dyn Store>>> =
            const { std::cell::RefCell::new(None) };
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
        let mut shown = Mutable(content);
        with_store(|store| push_key::present(&mut shown, store));
        handler.call((Retained::as_ptr(&shown.0).cast_mut(),));
    }

    /// A UNMutableNotificationContent, as [`push_key::present`] edits it.
    struct Mutable(Retained<AnyObject>);

    impl Mutable {
        fn user_info(&self) -> Option<Retained<AnyObject>> {
            // SAFETY: `userInfo` gives the notification's dictionary.
            unsafe { msg_send![&*self.0, userInfo] }
        }
    }

    impl Content for Mutable {
        fn info(&self, key: &str) -> Option<String> {
            let info = self.user_info()?;
            let key = NSString::from_str(key);
            // SAFETY: `objectForKey:` gives the value or nil.
            let value: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*info, objectForKey: &*key] };
            Some(value?.downcast::<NSString>().ok()?.to_string())
        }

        fn set_subtitle(&mut self, subtitle: &str) {
            let subtitle = NSString::from_str(subtitle);
            // SAFETY: `setSubtitle:` takes an NSString.
            unsafe {
                let _: () = msg_send![&*self.0, setSubtitle: &*subtitle];
            }
        }

        fn set_body(&mut self, body: &str) {
            let body = NSString::from_str(body);
            // SAFETY: `setBody:` takes an NSString.
            unsafe {
                let _: () = msg_send![&*self.0, setBody: &*body];
            }
        }

        fn set_info(&mut self, key: &str, value: &str) {
            let Some(class) = AnyClass::get(c"NSMutableDictionary") else {
                return;
            };
            let (value, key) = (NSString::from_str(value), NSString::from_str(key));
            // SAFETY: `dictionaryWithDictionary:` copies the user info (or none) into a mutable
            // dictionary, which takes a string for a string key, and `setUserInfo:` takes it.
            unsafe {
                let all: Retained<AnyObject> = match self.user_info() {
                    Some(info) => msg_send![class, dictionaryWithDictionary: &*info],
                    None => msg_send![class, dictionary],
                };
                let _: () = msg_send![&*all, setObject: &*value, forKey: &*key];
                let _: () = msg_send![&*self.0, setUserInfo: &*all];
            }
        }
    }

    /// The extension as the system drives it, on a Mac: the registered class gets
    /// `didReceiveNotificationRequest:withContentHandler:` with a real request and content, and
    /// the content handler gets what the extension made of it.
    #[cfg(all(test, target_os = "macos"))]
    mod tests {
        use std::cell::RefCell;
        use std::rc::Rc;

        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;
        use block2::RcBlock;
        use hpke::{Deserializable as _, Serializable as _};

        use super::*;
        use crate::push_key::memory::Memory;

        /// A request whose content has `info` as its user info.
        fn request(info: &[(&str, &str)]) -> Retained<AnyObject> {
            let dict_class = AnyClass::get(c"NSMutableDictionary").unwrap();
            let content_class = AnyClass::get(c"UNMutableNotificationContent").unwrap();
            let request_class = AnyClass::get(c"UNNotificationRequest").unwrap();
            // SAFETY: plain Foundation and UserNotifications calls with their documented types.
            unsafe {
                let dict: Retained<AnyObject> = msg_send![dict_class, dictionary];
                for (k, v) in info {
                    let (k, v) = (NSString::from_str(k), NSString::from_str(v));
                    let _: () = msg_send![&*dict, setObject: &*v, forKey: &*k];
                }
                let content: Retained<AnyObject> = msg_send![content_class, new];
                let role = NSString::from_str("Role: needs you");
                let _: () = msg_send![&*content, setBody: &*role];
                // A category the extension must leave as it came, before anything is opened.
                let category = NSString::from_str("other");
                let _: () = msg_send![&*content, setCategoryIdentifier: &*category];
                let _: () = msg_send![&*content, setUserInfo: &*dict];
                let id = NSString::from_str("thread-9");
                let none: *const AnyObject = std::ptr::null();
                msg_send![request_class, requestWithIdentifier: &*id, content: &*content, trigger: none]
            }
        }

        /// The content the content handler was given.
        fn handled(request: &AnyObject) -> Retained<AnyObject> {
            register();
            let class = AnyClass::get(PRINCIPAL).expect("the principal class is registered");
            let got: Rc<RefCell<Option<Retained<AnyObject>>>> = Rc::default();
            let slot = got.clone();
            let handler = RcBlock::new(move |content: *mut AnyObject| {
                // SAFETY: the handler is given the content, which it retains.
                *slot.borrow_mut() = unsafe { Retained::retain(content) };
            });
            // SAFETY: the registered method's signature: a request and a content handler.
            unsafe {
                let this: Retained<AnyObject> = msg_send![class, new];
                let _: () = msg_send![&*this, didReceiveNotificationRequest: request, withContentHandler: &*handler];
            }
            got.borrow()
                .clone()
                .expect("the content handler was called")
        }

        /// What the content handler was given: the body, the user info's strings and the category.
        fn delivered(request: &AnyObject) -> (String, Vec<(String, String)>, String) {
            let shown = Mutable(handled(request));
            let body: Retained<NSString> = unsafe { msg_send![&*shown.0, body] };
            let info = shown.user_info().expect("the user info stays");
            let keys: Retained<AnyObject> = unsafe { msg_send![&*info, allKeys] };
            let n: usize = unsafe { msg_send![&*keys, count] };
            let mut all = Vec::new();
            for i in 0..n {
                let key: Retained<NSString> = unsafe { msg_send![&*keys, objectAtIndex: i] };
                if let Some(v) = shown.info(&key.to_string()) {
                    all.push((key.to_string(), v));
                }
            }
            all.sort();
            let category: Retained<NSString> = unsafe { msg_send![&*shown.0, categoryIdentifier] };
            (body.to_string(), all, category.to_string())
        }

        fn keep(store: Memory) {
            STORE.with(|s| *s.borrow_mut() = Some(Box::new(store)));
        }

        #[test]
        fn a_keyed_notification_is_delivered_with_the_title_and_the_card_id() {
            let store = Memory::default();
            let key = push_key::public(&store).unwrap();
            let pk = <hpke::kem::DhP256HkdfSha256 as hpke::Kem>::PublicKey::from_bytes(
                &STANDARD.decode(key).unwrap(),
            )
            .unwrap();
            let (enc, ct) = hpke::single_shot_seal::<
                hpke::aead::AesGcm128,
                hpke::kdf::HkdfSha256,
                hpke::kem::DhP256HkdfSha256,
            >(
                &hpke::OpModeS::Base,
                &pk,
                push_key::INFO,
                br#"{"title":"Fix the flaky test","card_id":"42","origin":"https://box.example"}"#,
                b"",
            )
            .unwrap();
            keep(store);
            let (ct, enc) = (STANDARD.encode(ct), STANDARD.encode(enc.to_bytes()));
            let req = request(&[("thread", "9"), ("ct", &ct), ("enc", &enc)]);
            let (body, info, category) = delivered(&req);
            assert_eq!(body, "Fix the flaky test");
            assert_eq!(category, "other", "left as it came");
            let info: Vec<(&str, &str)> = info.iter().map(|(k, v)| (&**k, &**v)).collect();
            assert!(info.contains(&("card_id", "42")), "{info:?}");
            assert!(
                info.contains(&("origin", "https://box.example")),
                "{info:?}"
            );
            assert!(info.contains(&("thread", "9")), "the rest stays: {info:?}");
        }

        #[test]
        fn a_notification_with_text_is_delivered_with_a_subtitle_and_the_message() {
            let store = Memory::default();
            let key = push_key::public(&store).unwrap();
            let pk = <hpke::kem::DhP256HkdfSha256 as hpke::Kem>::PublicKey::from_bytes(
                &STANDARD.decode(key).unwrap(),
            )
            .unwrap();
            let (enc, ct) = hpke::single_shot_seal::<
                hpke::aead::AesGcm128,
                hpke::kdf::HkdfSha256,
                hpke::kem::DhP256HkdfSha256,
            >(
                &hpke::OpModeS::Base,
                &pk,
                push_key::INFO,
                br#"{"title":"Docs","card_id":"42","subtitle":"Docs","text":"Ready to ship."}"#,
                b"",
            )
            .unwrap();
            keep(store);
            let (ct, enc) = (STANDARD.encode(ct), STANDARD.encode(enc.to_bytes()));
            let req = request(&[("ct", &ct), ("enc", &enc)]);
            let content = handled(&req);
            let subtitle: Retained<NSString> = unsafe { msg_send![&*content, subtitle] };
            let body: Retained<NSString> = unsafe { msg_send![&*content, body] };
            assert_eq!(subtitle.to_string(), "Docs");
            assert_eq!(body.to_string(), "Ready to ship.");
        }

        #[test]
        fn a_notification_with_nothing_sealed_or_the_wrong_key_is_delivered_as_it_came() {
            keep(Memory::default());
            let (body, info, category) = delivered(&request(&[("thread", "9")]));
            assert_eq!(body, "Role: needs you");
            assert_eq!(info, vec![("thread".to_owned(), "9".to_owned())]);
            assert_eq!(category, "other", "left as it came");
            // Sealed text that does not open.
            let req = request(&[("thread", "9"), ("ct", "AAAA"), ("enc", "AAAA")]);
            let (body, info, category) = delivered(&req);
            assert_eq!(body, "Role: needs you");
            assert!(info.iter().all(|(k, _)| k != "card_id"), "{info:?}");
            assert_eq!(category, "other", "left as it came");
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
#[cfg_attr(test, allow(dead_code))]
fn main() {
    eprintln!(
        "yard-notify is the Mac's and the iPhone's notification extension; it runs only there"
    );
    std::process::exit(1);
}
