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

#[cfg(unix)]
#[test]
fn fiber_roles_refuse_non_utf8_global_flag_values() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    for flag in ["--direct", "--config", "--backup"] {
        let mut bytes = format!("{flag}=").into_bytes();
        bytes.push(0xff);
        let argument = OsString::from_vec(bytes);
        for role in [true, false] {
            let mut command = hermetic::command(env!("CARGO_BIN_EXE_yard"));
            if role {
                command.env("YARD_FIBER_ROLE", "1");
            } else {
                command.env_remove("YARD_FIBER_ROLE");
            }
            let result = command
                .args([OsString::from("read"), argument.clone()])
                .output()
                .unwrap();
            let error = String::from_utf8_lossy(&result.stderr);
            if role {
                assert!(!result.status.success());
                assert!(
                    error.contains(&format!("{flag} is not available in a Fiber role session")),
                    "{error}"
                );
            } else {
                assert!(
                    !error.contains("not available in a Fiber role session"),
                    "{error}"
                );
            }
        }
    }
}
