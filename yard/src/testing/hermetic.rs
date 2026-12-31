//! Shared hermetic helpers compiled here to capture this test crate's build environment.
#[allow(dead_code)] // Each including test crate uses a different subset of fixture helpers.
#[path = "../../store/src/store/testing_hermetic.rs"]
mod fixtures;
#[path = "../../store/src/testing/hermetic.rs"]
mod hermetic_core;

pub(crate) use fixtures::*;
use yard_store::store::testing::enable_test_runtime;
