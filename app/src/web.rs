//! The web build's entry point, which the browser calls once the module has loaded.

use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen(start)]
pub fn start() {
    crate::sample::app().run();
}
