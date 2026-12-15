use std::sync::Arc;

use yard_app::client::Http;
use yard_app::flags::Flags;
use yard_app::ui::{self, APP_ID, Device};

fn main() {
    // The app's own flags; the rest are Rune's (`app.md`, The toolkit).
    let flags = match Flags::parse(std::env::args().skip(1)) {
        Ok(flags) => flags,
        Err(e) => {
            eprintln!("yard-app: {e}");
            std::process::exit(2);
        }
    };
    rune::prewarm_gpu();
    rune::set_app_id(APP_ID);
    let prefs = flags.prefs(APP_ID);
    ui::app_with(Arc::new(Http::new()), prefs, Device::this(), flags).run();
}
