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
pub struct Own {
    pub(crate) now_bytes: u64,
    pub peak_bytes: u64,
}

/// This process's memory, or `None` where the system does not say.
#[cfg(target_os = "linux")]
pub fn own() -> Option<Own> {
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

/// glibc's allocation accounting, not a resident-memory measurement.
/// In-use includes thread caches; mmap allocations are counted separately
/// by glibc and included in `in_use_bytes` here. Free bytes may already
/// have been returned to the kernel by `malloc_trim`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Allocator {
    pub(crate) in_use_bytes: u64,
    pub(crate) free_bytes: u64,
    pub(crate) arenas: Option<u64>,
}

/// Read the allocator without changing its policy or trimming it.
pub(crate) fn allocator() -> Option<Allocator> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: mallinfo2 returns a value and synchronizes its own access.
        let info = unsafe { libc::mallinfo2() };
        Some(Allocator {
            in_use_bytes: (info.uordblks + info.hblkhd) as u64,
            free_bytes: info.fordblks as u64,
            arenas: arena_count(),
        })
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    None
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn arena_count() -> Option<u64> {
    let mut buffer = std::ptr::null_mut();
    let mut length = 0;
    // SAFETY: the stream owns its buffer until fclose; after fclose the
    // caller owns it and must free it. Both output pointers remain valid.
    unsafe {
        let stream = libc::open_memstream(&mut buffer, &mut length);
        if stream.is_null() {
            return None;
        }
        let read = libc::malloc_info(0, stream);
        let closed = libc::fclose(stream);
        let count = if read == 0 && closed == 0 && !buffer.is_null() {
            let xml = std::slice::from_raw_parts(buffer.cast::<u8>(), length);
            Some(
                xml.windows(b"<heap nr=".len())
                    .filter(|part| *part == b"<heap nr=")
                    .count() as u64,
            )
        } else {
            None
        };
        libc::free(buffer.cast());
        count
    }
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

/// Trim at a dispatcher boundary, including when no app is reading.
/// An over-limit boundary logs allocator accounting and resident memory
/// before and after; other threads can allocate between these readings.
pub(crate) fn trim_after_work() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let before = own().filter(|own| own.now_bytes >= NOW_LIMIT_MB << 20);
        let allocated = before.and_then(|_| allocator());
        trim();
        if let Some(before) = before {
            eprintln!(
                "yardd: memory at dispatcher end: before={before:?} allocator={allocated:?}; after={:?} allocator={:?}",
                own(),
                allocator(),
            );
        }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    trim();
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    #[test]
    fn a_process_reads_its_own_memory_and_peak() {
        let held = vec![1_u8; 32 << 20];
        let own = super::own().expect("the system says");
        assert!(own.now_bytes >= 32 << 20, "{own:?}");
        assert!(own.peak_bytes >= 32 << 20, "{own:?}");
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            let allocator = super::allocator().expect("glibc accounts for allocations");
            assert!(allocator.in_use_bytes >= 32 << 20, "{allocator:?}");
            assert!(allocator.arenas > Some(0), "{allocator:?}");
        }
        drop(std::hint::black_box(held));
    }
}
