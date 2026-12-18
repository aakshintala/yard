//! Notifications (app.md, Notifications): the system's permission, its settings page, a press on
//! a notification and the iPhone's badge, all through `rune-notify`; the device's name for its
//! label; and on the Mac the push address, which comes to the application's delegate only.
//!
//! On the Mac the app adds `application:didRegisterForRemoteNotificationsWithDeviceToken:` and
//! `application:didFailToRegisterForRemoteNotificationsWithError:` to Rune's delegate class
//! ([`DELEGATE`]), and [`check`] says whether the class can still take them. On the iPhone the
//! address comes through Rune's hook (`App::on_remote_notification_token`) instead.
//!
//! Under test nothing reaches the system: the permission is the one a test sets
//! ([`set_permission`], [`answer`]) and each settings page opened is counted
//! ([`settings_opened`]), on the test's own thread.

/// What the system lets the app do with notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allowed {
    /// Allowed, loudly or quietly.
    Yes,
    /// Not asked yet: the system shows its prompt once, on the first ask.
    NotAsked,
    /// Refused at the prompt, or turned off in system settings since.
    Off,
    /// This build can not show notifications: not a bundled app, or not a Mac or an iPhone.
    Unavailable,
}

/// The name of Rune's application delegate class on the Mac, winit's.
pub const DELEGATE: &str = "WinitApplicationDelegate";

/// The longest label a device has (console-api.md, `devices[].label`).
pub const LABEL_MAX: usize = 40;

/// The thread a press on a notification opens. `yardd` sends the thread as the notification's
/// collapse id, `thread-<id>`, which the system gives as the notification's id; a `thread` in its
/// user info, when it comes as a string, is taken first. `None` opens the app at home.
pub fn thread_of(id: &str, info: Option<&str>) -> Option<u64> {
    info.and_then(|t| t.trim().parse().ok())
        .or_else(|| id.strip_prefix("thread-")?.parse().ok())
}

/// The push address as `yardd` takes it: lower-case hex.
pub fn hex(token: &[u8]) -> String {
    token.iter().map(|b| format!("{b:02x}")).collect()
}

/// A device's label from the name the system gives it: one line, trimmed, cut to [`LABEL_MAX`]
/// characters; "This device" when the system gives none.
pub fn label_of(name: &str) -> String {
    let line: String = name.chars().filter(|c| !c.is_control()).collect();
    let cut: String = line.trim().chars().take(LABEL_MAX).collect();
    match cut.trim() {
        "" => "This device".into(),
        cut => cut.into(),
    }
}

/// This device's label: its name as the system gives it, through [`label_of`].
pub fn label() -> String {
    label_of(&system::name())
}

/// Reads the system's permission and gives it to `done`, from any thread.
pub fn permission(done: impl FnOnce(Allowed) + Send + 'static) {
    #[cfg(not(test))]
    system::permission(done);
    #[cfg(test)]
    done(PERMISSION.with(std::cell::Cell::get));
}

/// Asks the system for permission, which shows its prompt only the first time, and gives the
/// answer to `done`, from any thread.
pub fn ask(done: impl FnOnce(Allowed) + Send + 'static) {
    #[cfg(not(test))]
    system::ask(done);
    #[cfg(test)]
    {
        if PERMISSION.with(std::cell::Cell::get) == Allowed::NotAsked {
            PERMISSION.with(|p| p.set(ANSWER.with(std::cell::Cell::get)));
        }
        permission(done);
    }
}

/// Opens the system's notification settings for the app: the app's page in Settings on the
/// iPhone, System Settings › Notifications on the Mac.
pub fn open_settings() {
    #[cfg(not(test))]
    system::open_settings();
    #[cfg(test)]
    OPENED.with(|n| n.set(n.get() + 1));
}

/// Calls `pressed` with the thread of each notification pressed, from any thread, and on the Mac
/// brings the window forward. Set it before the app runs: a press that launched the app comes too.
pub fn on_press(pressed: impl Fn(Option<u64>) + Send + Sync + 'static) {
    #[cfg(not(test))]
    system::on_press(pressed);
    #[cfg(test)]
    drop(pressed);
}

/// Brings the Mac's window forward after a press. Call it on the UI thread.
pub fn to_front() {
    #[cfg(all(target_os = "macos", not(test)))]
    rune_notify::bring_to_front();
}

/// Lets a press that launched the iPhone app reach [`on_press`]. Call it before the app runs.
pub fn prepare() {
    #[cfg(all(target_os = "ios", not(test)))]
    rune_notify::prepare();
}

/// Whether Rune's delegate on the Mac can take the two methods: its class is there and
/// implements neither. Call it once the event loop exists, which registers the class. `Ok`
/// off the Mac, where nothing is added.
pub fn check() -> Result<(), String> {
    #[cfg(all(target_os = "macos", not(test)))]
    return mac::check();
    #[cfg(not(all(target_os = "macos", not(test))))]
    Ok(())
}

/// The Mac: adds the two methods to Rune's delegate, which give the address or the failure to
/// `got` on the UI thread, and asks the system for the address. Fails as [`check`] does. Off the
/// Mac it does nothing: the iPhone asks with `Tx::register_remote_notifications`.
pub fn register_mac(
    got: impl Fn(Result<Vec<u8>, String>) + Send + Sync + 'static,
) -> Result<(), String> {
    #[cfg(all(target_os = "macos", not(test)))]
    return mac::register(Box::new(got));
    #[cfg(not(all(target_os = "macos", not(test))))]
    {
        drop(got);
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    static PERMISSION: std::cell::Cell<Allowed> = const { std::cell::Cell::new(Allowed::NotAsked) };
    static ANSWER: std::cell::Cell<Allowed> = const { std::cell::Cell::new(Allowed::Yes) };
    static OPENED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Test only: the permission the system holds now, on this thread.
#[cfg(test)]
pub fn set_permission(a: Allowed) {
    PERMISSION.with(|p| p.set(a));
}

/// Test only: what the owner answers the system's prompt, on this thread.
#[cfg(test)]
pub fn answer(a: Allowed) {
    ANSWER.with(|p| p.set(a));
}

/// Test only: how many times the settings page was opened on this thread.
#[cfg(test)]
pub fn settings_opened() -> u32 {
    OPENED.with(std::cell::Cell::get)
}

/// The calls that reach the system, through `rune-notify` on the Mac and the iPhone.
#[cfg(not(test))]
mod system {
    use super::Allowed;

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    fn allowed(p: rune_notify::Permission) -> Allowed {
        use rune_notify::Permission as P;
        match p {
            P::Allowed | P::Provisional => Allowed::Yes,
            P::NotDetermined => Allowed::NotAsked,
            P::Denied => Allowed::Off,
            _ => Allowed::Unavailable,
        }
    }

    pub(super) fn permission(done: impl FnOnce(Allowed) + Send + 'static) {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        rune_notify::permission(move |p| done(allowed(p)));
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        done(Allowed::Unavailable);
    }

    pub(super) fn ask(done: impl FnOnce(Allowed) + Send + 'static) {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        rune_notify::request_permission(move |p| done(allowed(p)));
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        done(Allowed::Unavailable);
    }

    pub(super) fn open_settings() {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let Err(e) = rune_notify::open_settings() {
            eprintln!("yard-app: notification settings: {e}");
        }
    }

    pub(super) fn on_press(pressed: impl Fn(Option<u64>) + Send + Sync + 'static) {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        rune_notify::on_click(move |c| pressed(super::thread_of(&c.id, c.get("thread"))));
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        drop(pressed);
    }

    /// The device's name: `UIDevice.name` on the iPhone, the computer's name on the Mac.
    pub(super) fn name() -> String {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2::runtime::AnyClass;
        use objc2_foundation::NSString;
        #[cfg(target_os = "ios")]
        let (class, get) = (c"UIDevice", objc2::sel!(currentDevice));
        #[cfg(target_os = "macos")]
        let (class, get) = (c"NSHost", objc2::sel!(currentHost));
        let Some(class) = AnyClass::get(class) else {
            return String::new();
        };
        // SAFETY: `currentDevice` and `currentHost` take nothing and give the one object;
        // `name` and `localizedName` give an NSString or nil.
        unsafe {
            let this: Option<Retained<objc2::runtime::AnyObject>> =
                msg_send![class, performSelector: get];
            let Some(this) = this else {
                return String::new();
            };
            #[cfg(target_os = "ios")]
            let name: Option<Retained<NSString>> = msg_send![&*this, name];
            #[cfg(target_os = "macos")]
            let name: Option<Retained<NSString>> = msg_send![&*this, localizedName];
            name.map(|n| n.to_string()).unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod system {
    pub(super) fn name() -> String {
        "The owner's iPhone".into()
    }
}

/// The Mac's push address: the two methods added to Rune's application delegate.
#[cfg(all(target_os = "macos", not(test)))]
mod mac {
    use std::ffi::CString;
    use std::sync::OnceLock;

    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::sel;
    use objc2_foundation::NSString;

    type Got = Box<dyn Fn(Result<Vec<u8>, String>) + Send + Sync>;

    /// Where the added methods give what the system sent; set once.
    static GOT: OnceLock<Got> = OnceLock::new();

    fn selectors() -> [Sel; 2] {
        [
            sel!(application:didRegisterForRemoteNotificationsWithDeviceToken:),
            sel!(application:didFailToRegisterForRemoteNotificationsWithError:),
        ]
    }

    fn class() -> Result<&'static AnyClass, String> {
        let name = CString::new(super::DELEGATE).expect("no NUL in the name");
        AnyClass::get(&name)
            .ok_or_else(|| format!("Rune's app delegate {} is gone", super::DELEGATE))
    }

    pub(super) fn check() -> Result<(), String> {
        let class = class()?;
        for sel in selectors() {
            if class.instance_method(sel).is_some() {
                return Err(format!(
                    "Rune's app delegate already implements {}",
                    sel.name().to_string_lossy()
                ));
            }
        }
        Ok(())
    }

    extern "C-unwind" fn registered(
        _: *mut AnyObject,
        _: Sel,
        _: *mut AnyObject,
        token: *mut AnyObject,
    ) {
        // SAFETY: the system gives an NSData; `length` and `bytes` are its own.
        let bytes = unsafe {
            let len: usize = msg_send![token, length];
            let at: *const u8 = msg_send![token, bytes];
            if at.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(at, len).to_vec()
            }
        };
        if let Some(got) = GOT.get() {
            got(Ok(bytes));
        }
    }

    extern "C-unwind" fn failed(
        _: *mut AnyObject,
        _: Sel,
        _: *mut AnyObject,
        error: *mut AnyObject,
    ) {
        // SAFETY: the system gives an NSError, whose `localizedDescription` is an NSString.
        let why = unsafe {
            let why: Option<Retained<NSString>> = msg_send![error, localizedDescription];
            why.map(|w| w.to_string())
                .unwrap_or_else(|| "the system gave no reason".into())
        };
        if let Some(got) = GOT.get() {
            got(Err(why));
        }
    }

    pub(super) fn register(got: Got) -> Result<(), String> {
        if GOT.get().is_none() {
            check()?;
            let class = class()? as *const AnyClass as *mut AnyClass;
            let added = [
                registered as extern "C-unwind" fn(_, _, _, _),
                failed as extern "C-unwind" fn(_, _, _, _),
            ];
            for (sel, imp) in selectors().into_iter().zip(added) {
                // SAFETY: both functions take (self, _cmd, NSApplication, object) and give
                // nothing, as "v@:@@" says; the class is registered, and a method is added once.
                let ok = unsafe {
                    let imp: Imp = std::mem::transmute(imp);
                    objc2::ffi::class_addMethod(class, sel, imp, c"v@:@@".as_ptr())
                };
                if !ok.as_bool() {
                    return Err(format!(
                        "Rune's app delegate refused {}",
                        sel.name().to_string_lossy()
                    ));
                }
            }
            let _ = GOT.set(got);
        }
        let Some(app) = AnyClass::get(c"NSApplication") else {
            return Err("no NSApplication".into());
        };
        // SAFETY: `sharedApplication` gives the app's one NSApplication, and
        // `registerForRemoteNotifications` takes nothing.
        unsafe {
            let app: Option<Retained<AnyObject>> = msg_send![app, sharedApplication];
            if let Some(app) = app {
                let _: () = msg_send![&*app, registerForRemoteNotifications];
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_opens_the_thread_named_by_its_id_or_its_info() {
        assert_eq!(thread_of("thread-412", None), Some(412));
        assert_eq!(thread_of("A1B2-C3", Some("77")), Some(77));
        assert_eq!(thread_of("thread-412", Some("77")), Some(77));
        assert_eq!(
            thread_of("A1B2-C3", None),
            None,
            "no thread: the app opens at home"
        );
        assert_eq!(thread_of("thread-", None), None);
    }

    #[test]
    fn the_address_is_lower_case_hex() {
        assert_eq!(hex(&[0x0a, 0xff, 0x10]), "0aff10");
    }

    #[test]
    fn a_label_is_the_device_name_cut_to_40_characters() {
        assert_eq!(label_of("The owner's iPhone"), "The owner's iPhone");
        let long = "é".repeat(50);
        assert_eq!(label_of(&long).chars().count(), LABEL_MAX);
        assert_eq!(label_of("  Mac\n mini  "), "Mac mini");
        assert_eq!(label_of(" \n "), "This device");
        assert_eq!(label(), "The owner's iPhone");
    }

    #[test]
    fn under_test_the_prompt_answers_once_and_settings_are_counted() {
        set_permission(Allowed::NotAsked);
        answer(Allowed::Off);
        let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for _ in 0..2 {
            let got = got.clone();
            ask(move |a| got.lock().unwrap().push(a));
        }
        answer(Allowed::Yes);
        let again = got.clone();
        ask(move |a| again.lock().unwrap().push(a));
        assert_eq!(
            *got.lock().unwrap(),
            [Allowed::Off; 3],
            "no re-ask once refused"
        );
        let before = settings_opened();
        open_settings();
        assert_eq!(settings_opened(), before + 1);
    }
}
