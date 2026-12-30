//! The app's binary: it parses the app's own flags, exiting 2 on a bad one, and starts the app
//! with `ui::start`, which opens the prefs the flags name. Before it starts, it installs the
//! hooks that record how the app ends (`ended`). Everything else is in the library.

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
    #[cfg(feature = "page-viewer")]
    if let Some(source) = flags.page_source.clone() {
        rune::prewarm_gpu();
        rune::set_app_id(APP_ID);
        ui::page_viewer::run(source, Device::this());
        return;
    }
    // How this launch ends is kept beside the settings, and sent on the next (app.md, "How the
    // app last ended").
    if let Some(dir) = yard_app::ended::dir(flags.prefs(APP_ID).path()) {
        let info = Device::this().info;
        let build = match info.commit {
            Some(commit) => format!("{} ({commit})", info.version),
            None => info.version,
        };
        yard_app::ended::install(dir, &build);
    }
    rune::prewarm_gpu();
    rune::set_app_id(APP_ID);
    // A press on a notification that launches the iPhone app reaches the app (app.md, Notifications).
    yard_app::platform::notify::prepare();
    ui::start(Arc::new(Http::new()), Device::this(), flags).run();
    yard_app::ended::returned();
}
