//! This process's creation time from the kernel, on the Mac and the iPhone.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// As large as the kernel's `kinfo_proc` (648 bytes), which opens with the start time.
#[repr(C)]
struct KinfoProc {
    start_sec: i64,
    start_usec: i32,
    rest: [u8; 636],
}

unsafe extern "C" {
    fn sysctl(
        name: *mut i32,
        namelen: u32,
        old: *mut core::ffi::c_void,
        oldlen: *mut usize,
        new: *mut core::ffi::c_void,
        newlen: usize,
    ) -> i32;
}

/// No estimate is returned when the kernel does not give a complete, valid timestamp.
pub(crate) fn process_start() -> Option<SystemTime> {
    // CTL_KERN, KERN_PROC, KERN_PROC_PID, this process.
    let mut name = [1, 14, 1, i32::try_from(std::process::id()).ok()?];
    let mut info = std::mem::MaybeUninit::<KinfoProc>::zeroed();
    let mut size = std::mem::size_of::<KinfoProc>();
    // SAFETY: `name` holds the four numbers its length says, and the kernel writes at most
    // `size` bytes to the buffer, which is that large.
    let failed = unsafe {
        sysctl(
            name.as_mut_ptr(),
            4,
            info.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if failed != 0 || size != std::mem::size_of::<KinfoProc>() {
        return None;
    }
    // SAFETY: the buffer was zeroed and every bit pattern of its integers is valid.
    let info = unsafe { info.assume_init() };
    let micros = u32::try_from(info.start_usec)
        .ok()
        .filter(|u| *u < 1_000_000)?;
    let secs = u64::try_from(info.start_sec).ok().filter(|s| *s > 0)?;
    UNIX_EPOCH.checked_add(Duration::new(secs, micros * 1000))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    /// Compared with `ps`, which prints the start to the second: a wrong layout would send
    /// launch times that never happened.
    #[test]
    fn the_start_is_the_one_ps_gives() {
        let out = std::process::Command::new("ps")
            .args(["-o", "etime=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let elapsed = text
            .trim()
            .split([':', '-'])
            .fold(0.0, |sum, part| sum * 60.0 + part.parse::<f64>().unwrap());
        let ours = super::process_start().unwrap().elapsed().unwrap();
        assert!((ours.as_secs_f64() - elapsed).abs() < 3.0);
    }
}
