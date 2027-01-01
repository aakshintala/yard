//! The CLI refuses bypass flags only inside a Fiber role's shell.

use crate::hermetic;

#[test]
fn fiber_roles_cannot_use_global_bypass_flags() {
    for flag in ["--direct", "--config", "--backup"] {
        for args in [vec![flag, "--help"], vec!["post", flag, "--help"]] {
            let role = hermetic::command(env!("CARGO_BIN_EXE_yard"))
                .env("YARD_FIBER_ROLE", "1")
                .args(&args)
                .output()
                .unwrap();
            assert!(!role.status.success(), "{args:?}");
            assert!(
                String::from_utf8_lossy(&role.stderr)
                    .contains("not available in a Fiber role session")
            );
            let outside = hermetic::command(env!("CARGO_BIN_EXE_yard"))
                .env_remove("YARD_FIBER_ROLE")
                .args(&args)
                .output()
                .unwrap();
            assert!(
                !String::from_utf8_lossy(&outside.stderr)
                    .contains("not available in a Fiber role session")
            );
        }
    }
}
