use std::sync::Arc;

use rune::prefs::Prefs;
use yard_app::client::Http;
use yard_app::ui::{self, APP_ID, Device};

fn main() {
    rune::prewarm_gpu();
    rune::set_app_id(APP_ID);
    ui::app(Arc::new(Http::new()), Prefs::open(APP_ID), Device::this()).run();
}
