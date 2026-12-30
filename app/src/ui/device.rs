//! Shared UI device implementation.

use super::*;

/// What the app knows of the device it runs on.
#[derive(Clone)]
pub struct Device {
    /// The iPhone, where the number keyboard is used; About opens from the version at the foot
    /// of Settings on both, and on the Mac from the app's menu too.
    pub(crate) phone: bool,
    /// The profile the app was installed with.
    pub(crate) profile: Profile,
    /// The version and commit the app's bundle records.
    pub info: Info,
    /// The clock, in milliseconds since 1970 UTC.
    pub(crate) now: fn() -> i64,
    /// The time zone its days are read in.
    pub(crate) zone: profile::Zone,
    /// The size of the window inside its safe area, in points, as it was last drawn.
    pub(crate) pane: [f32; 2],
    /// Points the window's own controls take at the leading edge of its top, as last drawn: the
    /// Mac's close, minimise and zoom buttons. 0 on the iPhone.
    pub(crate) controls: f32,
    /// Points at the top of the window that its controls take, as last drawn: the band the
    /// full-size image keeps its own controls below. 0 on the iPhone.
    pub(crate) band: f32,
    /// The last write to the app's settings failed: what they keep lasts only until the app
    /// quits (D-605-1). Set from the state when drawn.
    pub(crate) unsaved: bool,
    /// iPhone's box: which is focused and whose + menu is open (`phone_box`). Set when drawn.
    pub(crate) boxed: phone_box::Focus,
    /// The box whose model menu is open.
    pub(crate) picking: Option<attach::Target>,
    /// The app's own text size, in percent of the device's (`text_size`): the device's first step
    /// in `State::device`, which Actual size goes back to, and the step drawn once drawn.
    pub(crate) text_size: u32,
    /// The kept theme, "System", "Light" or "Dark" (`theme`), for Settings' row. Set from the
    /// state when drawn.
    pub(crate) theme: ColorScheme,
    /// The Mac box's formatting row is shown (`mac_box`). Set from the state when drawn.
    pub(crate) formatting: bool,
    /// Home's New thread menu is open (`new_thread`). Set from the state when drawn.
    pub(crate) new_thread: bool,
    /// The System panel is open (`system_panel`). Set from the state when drawn.
    pub(crate) system_panel: bool,
    /// The pane is drawn as a card, with the line under its header (`card`). `None` under 900
    /// points and on the iPhone, and on a screen drawn outside the Mac's shell. Set by `wide`.
    pub(crate) card: Option<card::Card>,
    /// The system asks for reduced motion: the full-size image fades as a drag closes it rather
    /// than following the finger (t-1168). Set when drawn.
    pub(crate) reduced_motion: bool,
}

impl Device {
    /// This device: its platform and the profile in the app's own bundle.
    pub fn this() -> Device {
        Device {
            phone: cfg!(target_os = "ios"),
            profile: profile::embedded(),
            info: bundle::embedded(),
            now: profile::now_ms,
            zone: profile::local,
            pane: [0.0, 0.0],
            controls: 0.0,
            band: 0.0,
            unsaved: false,
            boxed: phone_box::Focus::default(),
            picking: None,
            text_size: text_size::first(cfg!(target_os = "ios")),
            theme: ColorScheme::System,
            formatting: true,
            new_thread: false,
            system_panel: false,
            card: None,
            reduced_motion: false,
        }
    }
}
