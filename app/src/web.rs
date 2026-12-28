//! The web build's entry point, which the browser calls once the module has loaded.

use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen(start)]
pub(crate) fn start() {
    crate::sample::app().run();
}

/// Tells the page that Home's reads have landed, which the browser test waits for.
pub(crate) fn home_read() {
    // Setting a property of the window cannot fail.
    let _ = js_sys::Reflect::set(&js_sys::global(), &"yardHomeRead".into(), &true.into());
}
