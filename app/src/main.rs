//! The app's binary: it parses the app's own flags, exiting 2 on a bad one, and starts the app
//! with `ui::start`, which opens the prefs the flags name. Everything else is in the library.

use std::sync::Arc;

use yard_app::client::Http;
use yard_app::flags::Flags;
use yard_app::ui::{self, APP_ID, Device};

fn main() {
    // The app's own flags; the rest are Rune's (`app.md`, The toolkit).
    let flags = match Flags::parse(std::env::args_os().skip(1)) {
        Ok(flags) => flags,
        Err(e) => {
            eprintln!("yard-app: {e}");
            std::process::exit(2);
        }
    };
    rune::prewarm_gpu();
    rune::set_app_id(APP_ID);
    // A press on a notification that launches the iPhone app reaches the app (app.md, Notifications).
    yard_app::platform::notify::prepare();
    ui::start(Arc::new(Http::new()), Device::this(), flags).run();
}
