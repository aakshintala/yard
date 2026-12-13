//! Which host variables the `yard` build may be given. The build script reads
//! them as `cargo test` compiles, `hermetic.rs` filters with the same rule, and
//! this file is the one place the rule is written.

#![allow(dead_code)]

/// Whether the build may take `name` from the host: the settings cargo and the
/// toolchain read for compiling and linking (`CARGO_BUILD_*`, `CARGO_TARGET_*`,
/// `CARGO_PROFILE_*`, `RUSTUP_*`, `RUSTC*`, `RUSTFLAGS`, `RUSTDOCFLAGS`) and
/// what a macOS linker needs to find the SDK. Not a registry or credential
/// setting (`CARGO_REGISTRIES_*`, `CARGO_REGISTRY_*`, `CARGO_HTTP_*`,
/// `CARGO_NET_*`): the build is offline work on a vendored or cached tree and
/// runs build scripts, which would read a token.
pub(crate) fn passes(name: &str) -> bool {
    ["CARGO_BUILD_", "CARGO_TARGET_", "CARGO_PROFILE_"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || [
            "CARGO_TARGET_DIR",
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_ENCODED_RUSTDOCFLAGS",
        ]
        .contains(&name)
        || ["RUSTUP_", "RUSTC", "RUSTFLAGS", "RUSTDOCFLAGS"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || ["SDKROOT", "DEVELOPER_DIR", "MACOSX_DEPLOYMENT_TARGET"].contains(&name)
}
