//! What the `running` marker says about the machine (t-1197): the platform, device model and OS
//! version, read once at launch, and the app's memory footprint, read at each rewrite. Read only
//! for the report on how the app last ended (`ended`); nothing else may lean on it. The Apple
//! calls are `platform/device.rs`. The installed copy (t-1705) is read at launch too.

/// The installed copy of the app, as one line: the executable's path, its inode and its
/// modification time (`/…/Yard inode 1234 modified 1766…`). An install writes a new file, so one
/// of the three changes at every install, a reinstall of the same build included: the path on
/// the iPhone, where each install is a new container (UNVERIFIED), the inode, which the running
/// process pins so a replacement cannot take it, and the modification time, which a copy that
/// keeps timestamps does not change alone. `None` when any of them cannot be read.
#[cfg(unix)]
pub(crate) fn copy() -> Option<String> {
    copy_of(&std::env::current_exe().ok()?)
}

/// The identity of the file at `path`, as `copy` names the executable.
#[cfg(unix)]
fn copy_of(path: &std::path::Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(format!(
        "{} inode {} modified {}",
        path.display(),
        meta.ino(),
        modified.as_nanos()
    ))
}

/// Without a Unix file identity no copy is named, so no install is ever told apart.
#[cfg(not(unix))]
pub(crate) fn copy() -> Option<String> {
    None
}

/// The platform, device model and OS version, as one line: `iOS, device iPhone15,2, OS 18.2`.
pub(crate) fn platform() -> String {
    let platform = if cfg!(target_os = "ios") {
        "iOS"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        std::env::consts::OS
    };
    let model = model().unwrap_or_else(|| "unknown".into());
    let os = os().unwrap_or_else(|| "unknown".into());
    format!("{platform}, device {model}, OS {os}")
}

/// The app's memory footprint in bytes: `phys_footprint` from `task_info` on Apple, the figure
/// iOS ends an app by when it passes the device's limit; the resident size elsewhere.
pub(crate) fn footprint() -> Option<u64> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        crate::platform::device::footprint()
    }
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb * 1024)
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux")))]
    {
        None
    }
}

fn model() -> Option<String> {
    #[cfg(target_os = "ios")]
    {
        // `hw.machine` is the model on the iPhone (`iPhone15,2`); `hw.model` is its board.
        crate::platform::device::sysctl("hw.machine")
    }
    #[cfg(target_os = "macos")]
    {
        crate::platform::device::sysctl("hw.model")
    }
    #[cfg(target_os = "linux")]
    {
        let name = std::fs::read_to_string("/sys/devices/virtual/dmi/id/product_name").ok()?;
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux")))]
    {
        None
    }
}

/// The system version, or the kernel release on Linux.
pub(crate) fn os() -> Option<String> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        crate::platform::device::sysctl("kern.osproductversion")
    }
    #[cfg(target_os = "linux")]
    {
        let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok()?;
        let release = release.trim();
        (!release.is_empty()).then(|| release.to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_platform_names_its_device_and_os() {
        let p = platform();
        assert!(p.contains(", device ") && p.contains(", OS "), "{p}");
    }

    #[cfg(unix)]
    #[test]
    fn the_installed_copy_is_named_by_path_inode_and_time() {
        let copy = copy().expect("the test binary's copy is readable");
        assert!(
            copy.contains(" inode ") && copy.contains(" modified "),
            "{copy}"
        );
    }

    /// A reinstall of the same build at the same path: the same bytes, and the same modification
    /// time kept by the copy. Only the inode, a new file while the old one still exists, tells
    /// it from the file it replaced.
    #[cfg(unix)]
    #[test]
    fn a_same_build_replaced_at_the_same_path_changes_the_copy() {
        let dir = std::env::temp_dir().join(format!("yard-probe-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Yard");
        std::fs::write(&path, "the build").unwrap();
        let before = copy_of(&path).expect("the installed file is readable");
        let kept = std::fs::metadata(&path).unwrap().modified().unwrap();
        let next = dir.join("Yard.next");
        std::fs::write(&next, "the build").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&next)
            .unwrap()
            .set_modified(kept)
            .unwrap();
        std::fs::rename(&next, &path).unwrap();
        let after = copy_of(&path).expect("the replacement is readable");
        let _ = std::fs::remove_dir_all(&dir);
        assert_ne!(before, after, "a reinstall must read as a new copy");
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
    #[test]
    fn the_footprint_is_read() {
        assert!(footprint().is_some_and(|b| b > 0));
    }
}
