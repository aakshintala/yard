//! Mac process creation time from the kernel, for the opt-in app measurement.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[repr(C)]
struct ProcBsdInfo {
    fields: [u32; 12],
    comm: [u8; 16],
    name: [u8; 32],
    more: [u32; 6],
    start_sec: u64,
    start_usec: u64,
}

unsafe extern "C" {
    fn proc_pidinfo(
        pid: i32,
        flavor: i32,
        arg: u64,
        buffer: *mut core::ffi::c_void,
        size: i32,
    ) -> i32;
}

/// No estimate is returned when the kernel does not give a complete, valid timestamp.
pub(crate) fn process_start() -> Option<SystemTime> {
    let mut info = std::mem::MaybeUninit::<ProcBsdInfo>::uninit();
    let size = std::mem::size_of::<ProcBsdInfo>() as i32;
    // SAFETY: the buffer holds exactly the size supplied; PROC_PIDTBSDINFO writes that layout.
    let got = unsafe {
        proc_pidinfo(
            std::process::id() as i32,
            3,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if got != size {
        return None;
    }
    // SAFETY: a full-sized successful proc_pidinfo call initialized the structure.
    let info = unsafe { info.assume_init() };
    if info.start_usec >= 1_000_000 || info.start_sec == 0 {
        return None;
    }
    UNIX_EPOCH.checked_add(Duration::new(
        info.start_sec,
        (info.start_usec * 1000) as u32,
    ))
}
