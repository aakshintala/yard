//! This process's own memory, and the policy that has its allocator give
//! freed memory back (t-1495).
//!
//! Holds: The reading of what this process holds now and at its peak, the
//! limits `yardd` is held to, and the allocator settings `yardd` starts with.
//!
//! Edit it for: How `yardd`'s memory is measured, limited or given back.

/// `yardd` holds less than this of its own an hour after it starts.
pub(crate) const NOW_LIMIT_MB: u64 = 150;

/// `yardd`'s peak since it started stays under this.
pub(crate) const PEAK_LIMIT_MB: u64 = 300;

/// About the most memory one dispatcher pass holds in decoded ticket
/// histories so as not to load them again. Dropped when the pass ends.
pub(crate) const PASS_HISTORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;

/// What this process holds. On Linux `now` is its anonymous resident memory
/// (`RssAnon`) and `peak` the kernel's high-water mark (`VmHWM`), which
/// counts file pages too; on a Mac both are the footprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Own {
    pub(crate) now_bytes: u64,
    pub(crate) peak_bytes: u64,
}

/// This process's memory, or `None` where the system does not say.
#[cfg(target_os = "linux")]
pub(crate) fn own() -> Option<Own> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let bytes = |field: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(field))?;
        let kb: u64 = line.strip_suffix("kB")?.trim().parse().ok()?;
        Some(kb * 1024)
    };
    Some(Own {
        now_bytes: bytes("RssAnon:")?,
        peak_bytes: bytes("VmHWM:")?,
    })
}

/// This process's memory, or `None` where the system does not say.
#[cfg(target_os = "macos")]
pub(crate) fn own() -> Option<Own> {
    // SAFETY: the struct is plain integers, for which zero is a value.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    // SAFETY: the flavor names `rusage_info_v4`, which `info` is.
    let code = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V4,
            (&raw mut info).cast::<libc::rusage_info_t>(),
        )
    };
    (code == 0).then_some(Own {
        now_bytes: info.ri_phys_footprint,
        peak_bytes: info.ri_lifetime_max_phys_footprint,
    })
}

/// This process's memory, or `None` where the system does not say.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn own() -> Option<Own> {
    None
}

/// Have glibc give freed memory back to the kernel. Left alone, it raises
/// both thresholds as large blocks are freed, and each of its per-thread
/// pools then keeps what it freed: `yardd` held over 500 MB with a few MB in
/// use. Setting them fixes them. Call before any thread starts.
pub fn give_back_freed() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const THRESHOLD: libc::c_int = 128 * 1024;
        // SAFETY: `mallopt` takes two integers and only changes the
        // allocator's own settings.
        unsafe {
            libc::mallopt(libc::M_MMAP_THRESHOLD, THRESHOLD);
            libc::mallopt(libc::M_TRIM_THRESHOLD, THRESHOLD);
        }
    }
}

/// Give the pages of already freed memory back to the kernel. The thresholds
/// of [`give_back_freed`] return only large blocks and the top of a pool;
/// this returns the free pages in the middle too. Call after large work.
pub(crate) fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim` takes an integer and may run beside any
    // allocation.
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    #[test]
    fn a_process_reads_its_own_memory_and_peak() {
        let held = vec![1_u8; 32 << 20];
        let own = super::own().expect("the system says");
        assert!(own.now_bytes >= 32 << 20, "{own:?}");
        assert!(own.peak_bytes >= 32 << 20, "{own:?}");
        drop(std::hint::black_box(held));
    }
}
