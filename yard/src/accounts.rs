//! Unix users and groups by name and by id, from the system's databases.
//!
//! Edit it for: A lookup of a user or group, or validating a dedicated role
//! account against the OS account database.

use std::ffi::{CStr, CString};

/// The buffer the `_r` lookups fill; grown when the entry needs more.
const START: usize = 1024;
const MOST: usize = 1 << 20;

/// A user's uid and primary gid, by name. `None` when there is no such user
/// or the lookup fails.
pub fn user(name: &str) -> Option<(u32, u32)> {
    let name = CString::new(name).ok()?;
    let mut size = START;
    loop {
        let mut buf = vec![0 as libc::c_char; size];
        // SAFETY: zeroed is a valid `passwd`; it is only read after the
        // call fills it.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: every pointer is valid for the call and `buf` is `size`
        // bytes long.
        let code = unsafe {
            libc::getpwnam_r(
                name.as_ptr(),
                &raw mut entry,
                buf.as_mut_ptr(),
                size,
                &raw mut found,
            )
        };
        if code == libc::ERANGE && size < MOST {
            size *= 2;
            continue;
        }
        return (code == 0 && !found.is_null()).then_some((entry.pw_uid, entry.pw_gid));
    }
}

/// A user's home directory, from the system account database.
pub fn home(name: &str) -> Option<std::path::PathBuf> {
    let name = CString::new(name).ok()?;
    let mut size = START;
    loop {
        let mut buf = vec![0 as libc::c_char; size];
        // SAFETY: zeroed passwd is filled by getpwnam_r before use.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found = std::ptr::null_mut();
        // SAFETY: all pointers are valid and the buffer has the stated size.
        let code = unsafe {
            libc::getpwnam_r(
                name.as_ptr(),
                &raw mut entry,
                buf.as_mut_ptr(),
                size,
                &raw mut found,
            )
        };
        if code == libc::ERANGE && size < MOST {
            size *= 2;
            continue;
        }
        if code != 0 || found.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        // SAFETY: pw_dir points into the live buffer and is NUL terminated.
        return Some(std::path::PathBuf::from(
            unsafe { CStr::from_ptr(entry.pw_dir) }
                .to_string_lossy()
                .into_owned(),
        ));
    }
}

/// All of a user's primary and supplementary group IDs.
pub fn groups(name: &str) -> Option<Vec<u32>> {
    let (_, gid) = user(name)?;
    let name = CString::new(name).ok()?;
    #[cfg(target_os = "macos")]
    type GroupId = libc::c_int;
    #[cfg(not(target_os = "macos"))]
    type GroupId = libc::gid_t;
    let mut count: libc::c_int = 32;
    loop {
        let capacity = count;
        let mut groups = vec![0 as GroupId; count as usize];
        // SAFETY: the array holds count entries and name is NUL terminated.
        let result = unsafe {
            libc::getgrouplist(
                name.as_ptr(),
                gid as GroupId,
                groups.as_mut_ptr(),
                &raw mut count,
            )
        };
        if result >= 0 {
            groups.truncate(count as usize);
            #[cfg(target_os = "macos")]
            return Some(groups.into_iter().map(|gid| gid as u32).collect());
            #[cfg(not(target_os = "macos"))]
            return Some(groups);
        }
        if count <= capacity || count as usize > MOST {
            return None;
        }
    }
}

/// A group's gid, by name.
pub fn group(name: &str) -> Option<u32> {
    let name = CString::new(name).ok()?;
    let mut size = START;
    loop {
        let mut buf = vec![0 as libc::c_char; size];
        // SAFETY: as in `user`.
        let mut entry: libc::group = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::group = std::ptr::null_mut();
        // SAFETY: as in `user`.
        let code = unsafe {
            libc::getgrnam_r(
                name.as_ptr(),
                &raw mut entry,
                buf.as_mut_ptr(),
                size,
                &raw mut found,
            )
        };
        if code == libc::ERANGE && size < MOST {
            size *= 2;
            continue;
        }
        return (code == 0 && !found.is_null()).then_some(entry.gr_gid);
    }
}

/// A user's name, by uid.
pub fn user_name(uid: u32) -> Option<String> {
    let mut size = START;
    loop {
        let mut buf = vec![0 as libc::c_char; size];
        // SAFETY: as in `user`.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: as in `user`.
        let code = unsafe {
            libc::getpwuid_r(uid, &raw mut entry, buf.as_mut_ptr(), size, &raw mut found)
        };
        if code == libc::ERANGE && size < MOST {
            size *= 2;
            continue;
        }
        if code != 0 || found.is_null() {
            return None;
        }
        // SAFETY: the call filled `pw_name` with a NUL-terminated string in
        // `buf`, which is still alive.
        let name = unsafe { CStr::from_ptr(entry.pw_name) };
        return Some(name.to_string_lossy().into_owned());
    }
}

/// A group's name, by gid.
pub fn group_name(gid: u32) -> Option<String> {
    let mut size = START;
    loop {
        let mut buf = vec![0 as libc::c_char; size];
        // SAFETY: as in `user`.
        let mut entry: libc::group = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::group = std::ptr::null_mut();
        // SAFETY: as in `user`.
        let code = unsafe {
            libc::getgrgid_r(gid, &raw mut entry, buf.as_mut_ptr(), size, &raw mut found)
        };
        if code == libc::ERANGE && size < MOST {
            size *= 2;
            continue;
        }
        if code != 0 || found.is_null() {
            return None;
        }
        // SAFETY: as in `user_name`.
        let name = unsafe { CStr::from_ptr(entry.gr_name) };
        return Some(name.to_string_lossy().into_owned());
    }
}

/// Validate a freshly provisioned role account. Existing local accounts do
/// not opt into this stricter boundary. The administrator, not a caller's
/// environment, supplies the mapping and expected home.
pub(crate) fn dedicated_role(name: &str, expected_home: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let (uid, gid) = user(name).ok_or("role account does not exist")?;
    if !name.starts_with("yard-role-") || uid == 0 || name == "yard-role-" {
        return Err("target needs a dedicated yard-role account".into());
    }
    // SAFETY: geteuid has no preconditions.
    if uid != unsafe { libc::geteuid() } {
        return Err("runner uid does not match the target account".into());
    }
    if home(name).as_deref() != Some(expected_home) {
        return Err("target home differs from the account database".into());
    }
    if group_name(gid).as_deref() != Some(name)
        || groups(name).is_none_or(|groups| groups.iter().any(|group| *group != gid))
    {
        return Err("target account must belong only to its own group".into());
    }
    let meta = std::fs::symlink_metadata(expected_home).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
        return Err("target home must be a private account-owned directory (0700)".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_user_and_group_round_trip() {
        // SAFETY: neither has preconditions.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        let name = user_name(uid).unwrap();
        assert_eq!(user(&name).map(|(uid, _)| uid), Some(uid));
        let group_named = group_name(gid).unwrap();
        assert_eq!(group(&group_named), Some(gid));
        assert!(home(&name).is_some());
        assert!(groups(&name).unwrap().contains(&user(&name).unwrap().1));
        assert_eq!(home("no-such-user-yard-test"), None);
        assert_eq!(groups("no-such-user-yard-test"), None);
        assert_eq!(user("no-such-user-yard-test"), None);
        assert_eq!(group("no-such-group-yard-test"), None);
    }
}
