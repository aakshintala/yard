//! Notifications (app.md, Notifications): the system's permission, its settings page, a press on
//! a notification or on a permission card's buttons, the app's own "Not sent" notification and
//! the iPhone's badge, all through `rune-notify`, and the device's name for its
//! label. The push address is not here: on the iPhone it comes through Rune's hook
//! (`App::on_remote_notification_token`), and so does the Mac's, as long as the pin carries the hook (`MAC_HOOKS`; app.md, The toolkit).
//!
//! Under test nothing reaches the system: the permission is the one a test sets
//! ([`set_permission`], [`answer`]) and each settings page opened is counted
//! ([`settings_opened`]) and each line posted is recorded ([`posted`]), on the test's own thread. What the system gives, and what the app makes
//! of it, is plain Rust and tested on a Mac: the production calls ([`permission_via`],
//! [`on_press_via`]) take `rune-notify`'s entry point as a parameter, and a test gives them its
//! own. The entry points themselves, and the iPhone's address hook, need a device.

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

/// The longest label a device has (console-api.md, `devices[].label`).
pub const LABEL_MAX: usize = 40;

/// The thread a press on a notification opens. `yardd` sends the thread as a string in the
/// notification's user info, `thread`, which is taken first, and as its collapse id,
/// `thread-<id>`, which the system gives as the notification's id when it keeps it. `None` opens the app at home.
pub fn thread_of(id: &str, info: Option<&str>) -> Option<u64> {
    info.and_then(|t| t.trim().parse().ok())
        .or_else(|| id.strip_prefix("thread-")?.parse().ok())
}

/// What the app makes of the system's permission.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub fn allowed_of(p: rune_notify::Permission) -> Allowed {
    use rune_notify::Permission as P;
    match p {
        P::Allowed | P::Provisional => Allowed::Yes,
        P::NotDetermined => Allowed::NotAsked,
        P::Denied => Allowed::Off,
        _ => Allowed::Unavailable,
    }
}

/// The category `yardd` gives a permission card's notification (`aps.category`), which the app
/// registers with its two buttons (app.md, Encrypted notifications).
pub const CATEGORY: &str = "permission";
/// The id of the "Allow once" button.
pub const ALLOW: &str = "allow";
/// The id of the "Deny" button.
pub const DENY: &str = "deny";

/// What each button asks of the system, as `UNNotificationActionOptions`: the device unlocked
/// (`AuthenticationRequired`, 1) and the app brought forward (`Foreground`, 4). The app's work
/// after a press is a read and a write on a worker, and the pinned `rune-notify` answers the
/// system's response at once, before either is done; a backgrounded app can then be suspended
/// before it answers or says "Not sent". Foreground holds it awake for the whole press.
pub const BUTTON_OPTIONS: usize = 1 | 4;
/// The category's buttons in order: id, title, options. The registration reads this table, so
/// no button can be registered without [`BUTTON_OPTIONS`].
pub const BUTTONS: [(&str, &str, usize); 2] = [
    (ALLOW, "Allow once", BUTTON_OPTIONS),
    (DENY, "Deny", BUTTON_OPTIONS),
];

/// A press on a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// On the notification itself: the thread it opens, or Home for `None`.
    Open(Option<u64>),
    /// "Allow once" (`allow`) or "Deny" on a permission card's notification, with the card's
    /// post and the console's origin as the extension put them in the user info (`card_id`,
    /// `origin`), if it did (D-1124-2).
    Answer {
        allow: bool,
        card: Option<u64>,
        origin: Option<String>,
    },
}

/// What a press is: a button by its id (`action`), with the card in `card`, else a press that
/// opens [`thread_of`] of the notification's id and `thread`. A button the app does not know
/// opens as the notification would. `info` is the notification's user info: its `card_id` and
/// `origin` go with a button, an empty `origin` as none.
pub fn press_of(
    id: &str,
    thread: Option<&str>,
    action: Option<&str>,
    info: impl Fn(&str) -> Option<String>,
) -> Press {
    let answer = |allow| Press::Answer {
        allow,
        card: info("card_id").and_then(|c| c.trim().parse().ok()),
        origin: info("origin").filter(|o| !o.trim().is_empty()),
    };
    match action {
        Some(ALLOW) => answer(true),
        Some(DENY) => answer(false),
        _ => Press::Open(thread_of(id, thread)),
    }
}

/// The thread a press on a notification opens: [`thread_of`] of its id and its `thread` field.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub fn thread_of_click(c: &rune_notify::Click) -> Option<u64> {
    thread_of(&c.id, c.get("thread"))
}

/// What a press on a notification is: [`press_of`] of the system's click.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub fn press_of_click(c: &rune_notify::Click) -> Press {
    press_of(&c.id, c.get("thread"), c.action(), |key| {
        c.get(key).map(str::to_owned)
    })
}

/// Reads the permission through `read`, `rune_notify::permission` or `request_permission`, and
/// gives what the app makes of it to `done`. The entry point is a parameter so a test can stand in
/// for the system.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn permission_via(
    read: impl FnOnce(Box<dyn FnOnce(rune_notify::Permission) + Send>),
    done: impl FnOnce(Allowed) + Send + 'static,
) {
    read(Box::new(move |p| done(allowed_of(p))));
}

/// Hands `install`, `rune_notify::on_click`, a handler that gives `pressed` what each press is.
/// The entry point is a parameter so a test can press.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn on_press_via(
    install: impl FnOnce(Box<dyn Fn(rune_notify::Click) + Send + Sync>),
    pressed: impl Fn(Press) + Send + Sync + 'static,
) {
    install(Box::new(move |c| pressed(press_of_click(&c))));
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

/// The public half of this device's notification key, to send with its subscription as `key`
/// (app.md, Encrypted notifications): made once and kept in the Keychain group the app shares
/// with its notification extension, on the Mac and the iPhone alike. Under test the key is kept in
/// memory for the whole run, as the Keychain keeps it across launches. Call it off the UI thread.
pub fn key() -> Option<String> {
    #[cfg(test)]
    let store: Option<&dyn crate::push_key::Store> = Some(&*TEST_KEYS);
    #[cfg(not(test))]
    let store = device_store();
    key_in(store)
}

/// The public half of the key kept in `store`; none when this build has no store, so its
/// subscription carries no `key` and its notifications keep the role-only line.
fn key_in(store: Option<&dyn crate::push_key::Store>) -> Option<String> {
    store.and_then(crate::push_key::public)
}

/// Where this build keeps the key: the Keychain, on the Mac and the iPhone alike; none elsewhere.
/// A test of `key` swaps in memory, so this selection is what a test of its own checks.
fn device_store() -> Option<&'static dyn crate::push_key::Store> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    return Some(&super::keychain::Keychain);
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    None
}

#[cfg(test)]
static TEST_KEYS: std::sync::LazyLock<crate::push_key::memory::Memory> =
    std::sync::LazyLock::new(Default::default);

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

/// Calls `pressed` with each press on a notification or its buttons, from any thread. Set it
/// before the app runs: a press that launched the app comes too.
pub fn on_press(pressed: impl Fn(Press) + Send + Sync + 'static) {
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

/// Lets a press that launched the iPhone app reach [`on_press`], and registers the permission
/// category's buttons there. Call it before the app runs.
pub fn prepare() {
    #[cfg(all(target_os = "ios", not(test)))]
    {
        rune_notify::prepare();
        system::register_buttons();
    }
}

/// Posts one notification of the app's own that says `line`: a button's answer that was not
/// sent (app.md, Encrypted notifications). It has no buttons, so the permission category stays
/// as [`prepare`] registered it; a later one replaces an earlier one.
pub fn post_line(line: &str) {
    #[cfg(all(any(target_os = "macos", target_os = "ios"), not(test)))]
    if !rune_notify::post(&rune_notify::Notification::new("not-sent", line)) {
        eprintln!("yard-app: could not post: {line}");
    }
    #[cfg(test)]
    POSTED.with(|p| p.borrow_mut().push(line.to_owned()));
    #[cfg(not(any(test, target_os = "macos", target_os = "ios")))]
    let _ = line;
}

/// Whether the pinned Rune calls the push-address hook on the Mac (Rune PR 9663, with t-943). The
/// pin since t-943 carries it, so the Mac's permission press, address and sending are the
/// iPhone's, behind no `cfg`. A pin that loses the hook sets this back to `false`.
const MAC_HOOKS: bool = true;

/// Whether this device can not get a push address yet: the Mac, until [`MAC_HOOKS`].
pub const fn push_waits() -> bool {
    waits(cfg!(all(target_os = "macos", not(test))), MAC_HOOKS)
}

/// [`push_waits`] for a Mac (`mac`) whose Rune does or does not (`hooks`) carry the hook.
pub(crate) const fn waits(mac: bool, hooks: bool) -> bool {
    mac && !hooks
}

/// The line the Mac's Notifications sheet shows while [`push_waits`].
pub const WAITS: &str = "Push to this Mac waits on a Rune update";

#[cfg(test)]
thread_local! {
    static PERMISSION: std::cell::Cell<Allowed> = const { std::cell::Cell::new(Allowed::NotAsked) };
    static ANSWER: std::cell::Cell<Allowed> = const { std::cell::Cell::new(Allowed::Yes) };
    static OPENED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static POSTED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Test only: the lines [`post_line`] posted on this thread, oldest first.
#[cfg(test)]
pub fn posted() -> Vec<String> {
    POSTED.with(|p| p.borrow().clone())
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
    use super::{on_press_via, permission_via};

    pub(super) fn permission(done: impl FnOnce(Allowed) + Send + 'static) {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        permission_via(rune_notify::permission, done);
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        done(Allowed::Unavailable);
    }

    pub(super) fn ask(done: impl FnOnce(Allowed) + Send + 'static) {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        permission_via(rune_notify::request_permission, done);
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        done(Allowed::Unavailable);
    }

    pub(super) fn open_settings() {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let Err(e) = rune_notify::open_settings() {
            eprintln!("yard-app: notification settings: {e}");
        }
    }

    pub(super) fn on_press(pressed: impl Fn(super::Press) + Send + Sync + 'static) {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        on_press_via(rune_notify::on_click, pressed);
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        drop(pressed);
    }

    /// Registers [`super::CATEGORY`] with "Allow once" and "Deny", each needing the device
    /// unlocked and bringing the app forward ([`super::BUTTON_OPTIONS`]).
    /// Rune names no category and gives its buttons no options, so the app registers this one
    /// itself. It replaces the app's categories: the app posts nothing with Rune's buttons.
    #[cfg(target_os = "ios")]
    pub(super) fn register_buttons() {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject};
        use objc2_foundation::{NSArray, NSString};
        if !rune_notify::available() {
            return;
        }
        let (Some(action), Some(category), Some(center), Some(set)) = (
            AnyClass::get(c"UNNotificationAction"),
            AnyClass::get(c"UNNotificationCategory"),
            AnyClass::get(c"UNUserNotificationCenter"),
            AnyClass::get(c"NSSet"),
        ) else {
            return;
        };
        // SAFETY: each call is the documented class method with its documented argument types;
        // the app is bundled (`available`), so `currentNotificationCenter` does not throw.
        unsafe {
            let button =
                |&(id, title, options): &(&str, &str, usize)| -> Option<Retained<AnyObject>> {
                    msg_send![action, actionWithIdentifier: &*NSString::from_str(id),
                    title: &*NSString::from_str(title), options: options]
                };
            let (Some(allow), Some(deny)) =
                (button(&super::BUTTONS[0]), button(&super::BUTTONS[1]))
            else {
                return;
            };
            let buttons = NSArray::from_retained_slice(&[allow, deny]);
            let none = NSArray::<AnyObject>::new();
            let made: Option<Retained<AnyObject>> = msg_send![category,
                categoryWithIdentifier: &*NSString::from_str(super::CATEGORY),
                actions: &*buttons, intentIdentifiers: &*none, options: 0usize];
            let Some(made) = made else { return };
            let all: Option<Retained<AnyObject>> = msg_send![set, setWithObject: &*made];
            let here: Option<Retained<AnyObject>> = msg_send![center, currentNotificationCenter];
            if let (Some(all), Some(here)) = (all, here) {
                let _: () = msg_send![&*here, setNotificationCategories: &*all];
            }
        }
    }

    /// The device's name: `UIDevice.name` on the iPhone, the computer's name on the Mac; none
    /// elsewhere (`objc2` is an Apple-only dependency).
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    pub(super) fn name() -> String {
        String::new()
    }

    /// The device's name: `UIDevice.name` on the iPhone, the computer's name on the Mac.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The Mac keeps the key in the Keychain as the iPhone does, so it sends `key`; a build for
    /// neither has no store and sends none. `key` runs on memory under test, because an unsigned
    /// test binary cannot reach the Keychain's shared group: this checks the selection
    /// (`device_store`) and what `key_in` does with each answer. That the signed Mac app writes the
    /// key is the install's check on the device (README, First install, step 11).
    #[test]
    fn the_mac_and_the_iphone_keep_their_key_in_the_keychain() {
        assert_eq!(
            device_store().is_some(),
            cfg!(any(target_os = "macos", target_os = "ios"))
        );
        let memory = crate::push_key::memory::Memory::default();
        let key = key_in(Some(&memory)).expect("a build with a store sends a key");
        assert_eq!(key_in(Some(&memory)), Some(key), "the one key, made once");
        assert_eq!(*memory.puts.lock().unwrap(), 1);
        assert_eq!(key_in(None), None, "a build with no store sends no key");
    }

    #[test]
    fn the_mac_waits_only_until_rune_carries_the_hook() {
        assert!(waits(true, false), "a Mac on today's pin waits");
        assert!(
            !waits(true, true),
            "a Mac on a pin with the hook asks and registers"
        );
        assert!(!waits(false, false), "the iPhone never waits");
        assert!(!waits(false, true));
        assert!(!push_waits(), "tests run as the iPhone path");
        assert!(
            !waits(true, MAC_HOOKS),
            "the pinned Rune carries the Mac hook: the Mac offers the press and does not wait"
        );
    }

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

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn the_systems_permission_and_press_are_read_as_the_app_does() {
        use rune_notify::{Click, Permission as P};
        for (p, a) in [
            (P::Allowed, Allowed::Yes),
            (P::Provisional, Allowed::Yes),
            (P::NotDetermined, Allowed::NotAsked),
            (P::Denied, Allowed::Off),
        ] {
            assert_eq!(allowed_of(p), a, "{p:?}");
        }
        // What `yardd` sends: the thread as a string in the user info, and the collapse id.
        let press = |id: &str, info: &[(&str, &str)]| Click {
            id: id.into(),
            info: info
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
        };
        assert_eq!(
            thread_of_click(&press("A1B2", &[("thread", "412")])),
            Some(412)
        );
        assert_eq!(thread_of_click(&press("thread-412", &[])), Some(412));
        assert_eq!(thread_of_click(&press("A1B2", &[])), None);
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn the_production_calls_turn_the_systems_answers_into_the_apps() {
        use rune_notify::{Click, Permission as P};
        use std::sync::{Arc, Mutex};
        for (p, a) in [(P::Denied, Allowed::Off), (P::Allowed, Allowed::Yes)] {
            let got = Arc::new(Mutex::new(None));
            let to = got.clone();
            // A system that answers at once, as the entry point's callback may.
            permission_via(move |cb| cb(p), move |a| *to.lock().unwrap() = Some(a));
            assert_eq!(*got.lock().unwrap(), Some(a), "{p:?}");
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let to = seen.clone();
        let mut handler = None;
        on_press_via(|f| handler = Some(f), move |t| to.lock().unwrap().push(t));
        let handler = handler.expect("the handler is installed");
        for (id, thread) in [("A1B2", Some("412")), ("thread-9", None), ("A1B2", None)] {
            handler(Click {
                id: id.into(),
                info: thread
                    .map(|t| ("thread".to_owned(), t.to_owned()))
                    .into_iter()
                    .collect(),
            });
        }
        // A button: Rune puts its id in `rune.action`, beside the extension's `card_id`.
        handler(Click {
            id: "A1B2".into(),
            info: vec![
                ("thread".into(), "10".into()),
                ("card_id".into(), "19".into()),
                ("origin".into(), "https://box.example".into()),
                ("rune.action".into(), DENY.into()),
            ],
        });
        assert_eq!(
            *seen.lock().unwrap(),
            [
                Press::Open(Some(412)),
                Press::Open(Some(9)),
                Press::Open(None),
                Press::Answer {
                    allow: false,
                    card: Some(19),
                    origin: Some("https://box.example".into()),
                },
            ]
        );
    }

    #[test]
    fn a_button_answers_its_card_and_anything_else_opens() {
        let info = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(
            press_of(
                "A1B2",
                Some("10"),
                Some(ALLOW),
                info(&[("card_id", "19"), ("origin", "https://box.example")])
            ),
            Press::Answer {
                allow: true,
                card: Some(19),
                origin: Some("https://box.example".into()),
            }
        );
        assert_eq!(
            press_of("A1B2", None, Some(DENY), info(&[("card_id", " 19 ")])),
            Press::Answer {
                allow: false,
                card: Some(19),
                origin: None,
            },
            "no origin: the answer can not be sent, which the app says"
        );
        assert_eq!(
            press_of("A1B2", None, Some(ALLOW), info(&[("origin", " ")])),
            Press::Answer {
                allow: true,
                card: None,
                origin: None,
            },
            "no card, and a blank origin is none"
        );
        assert_eq!(
            press_of("thread-9", None, Some("other"), info(&[("card_id", "19")])),
            Press::Open(Some(9)),
            "a button the app does not know opens as the notification would"
        );
        assert_eq!(
            press_of("A1B2", Some("10"), None, info(&[])),
            Press::Open(Some(10))
        );
    }

    #[test]
    fn the_buttons_need_the_device_unlocked_and_keep_the_app_awake() {
        assert_eq!(
            BUTTONS.map(|(id, title, _)| (id, title)),
            [(ALLOW, "Allow once"), (DENY, "Deny")]
        );
        for (id, _, options) in BUTTONS {
            assert_eq!(options & 1, 1, "{id}: AuthenticationRequired");
            assert_eq!(options & 4, 4, "{id}: Foreground");
            assert_eq!(options & 2, 0, "{id}: not Destructive");
        }
    }

    #[test]
    fn under_test_a_line_posted_is_recorded() {
        let before = posted().len();
        post_line("Not sent: Yard unreachable");
        assert_eq!(posted()[before..], ["Not sent: Yard unreachable"]);
    }
}
