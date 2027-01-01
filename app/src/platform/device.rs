//! The device's model, OS version and the app's memory footprint, through `sysctlbyname` and
//! `task_info`, for the report on how the app last ended (`ended::probe`, t-1197).
//! The inspection viewer also reads resident memory and main-thread CPU time here for its report.

use std::ffi::{CString, c_char, c_int, c_void};

unsafe extern "C" {
    fn sysctlbyname(
        name: *const c_char,
        oldp: *mut c_void,
        oldlenp: *mut usize,
        newp: *mut c_void,
        newlen: usize,
    ) -> c_int;
    /// What `mach_task_self()` reads: the task's own port.
    static mach_task_self_: u32;
    fn task_info(task: u32, flavor: u32, info: *mut i32, count: *mut u32) -> c_int;
    #[cfg(all(feature = "page-viewer", target_os = "ios"))]
    fn clock_gettime(clock: c_int, time: *mut ThreadTime) -> c_int;
}

/// Darwin's CLOCK_THREAD_CPUTIME_ID is 16; the clock counts CPU, not elapsed time.
#[cfg(all(feature = "page-viewer", target_os = "ios"))]
#[repr(C)]
struct ThreadTime {
    seconds: i64,
    nanos: i64,
}

#[cfg(all(feature = "page-viewer", target_os = "ios"))]
pub(crate) fn thread_cpu_ns() -> Option<u64> {
    let mut time = ThreadTime {
        seconds: 0,
        nanos: 0,
    };
    // SAFETY: `time` is a writable Darwin timespec, and clock 16 is the calling thread's CPU clock.
    let ok = unsafe { clock_gettime(16, &mut time) };
    if ok != 0 || time.seconds < 0 || !(0..1_000_000_000).contains(&time.nanos) {
        return None;
    }
    (time.seconds as u64)
        .checked_mul(1_000_000_000)?
        .checked_add(time.nanos as u64)
}

/// A string sysctl, such as `hw.machine`.
pub(crate) fn sysctl(name: &str) -> Option<String> {
    let name = CString::new(name).ok()?;
    let mut len = 0usize;
    // SAFETY: a null buffer asks only for the length, written to `len`.
    let ok = unsafe {
        sysctlbyname(
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    // SAFETY: `buf` holds `len` bytes, and the call writes at most `len`.
    let ok = unsafe {
        sysctlbyname(
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 {
        return None;
    }
    buf.truncate(len);
    let text = String::from_utf8_lossy(&buf);
    let text = text.trim_end_matches('\0').trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// `task_vm_info_data_t` up to `phys_footprint`, its first revision's fields
/// (`TASK_VM_INFO_REV1_COUNT`); the kernel fills what `count` asks for.
#[repr(C)]
#[derive(Default)]
struct VmInfo {
    virtual_size: u64,
    region_count: i32,
    page_size: i32,
    /// `resident_size` through `compressed_lifetime`.
    sizes: [u64; 16],
    phys_footprint: u64,
}

const TASK_VM_INFO: u32 = 22;

#[cfg(feature = "page-viewer")]
pub(crate) fn resident_bytes() -> Option<u64> {
    let mut info = VmInfo::default();
    let mut count = (std::mem::size_of::<VmInfo>() / std::mem::size_of::<u32>()) as u32;
    // SAFETY: the buffer holds `count` 32-bit words and task_info writes no more than that.
    let ok = unsafe {
        task_info(
            mach_task_self_,
            TASK_VM_INFO,
            (&raw mut info).cast(),
            &mut count,
        )
    };
    let needed = (std::mem::offset_of!(VmInfo, sizes) + 8) / 4;
    (ok == 0 && count as usize >= needed && info.sizes[0] > 0).then_some(info.sizes[0])
}

pub(crate) fn footprint() -> Option<u64> {
    let mut info = VmInfo::default();
    let mut count = (std::mem::size_of::<VmInfo>() / std::mem::size_of::<u32>()) as u32;
    // SAFETY: `info` is `count` 32-bit words long, and `task_info` writes at most `count`.
    let ok = unsafe {
        task_info(
            mach_task_self_,
            TASK_VM_INFO,
            (&raw mut info).cast(),
            &mut count,
        )
    };
    let full = (std::mem::offset_of!(VmInfo, phys_footprint) + 8) / 4;
    (ok == 0 && count as usize >= full).then_some(info.phys_footprint)
}
