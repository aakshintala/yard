//! Compatibility paths for yard-values. Build identity belongs to the application.
pub use yard_values::*;

pub mod constants {
    pub use yard_values::constants::*;

    /// The version both sides must run: a skewed worker is refused. The package
    /// version and the commit built, or a hash of the sources when there is no
    /// git checkout (`build.rs`), so it differs between builds of different code.
    pub const VERSION: &str = env!("YARD_VERSION");
}
