//! Passive allocator sample; collection and policy remain in the application.

/// glibc's allocation accounting, not a resident-memory measurement.
/// In-use includes thread caches; mmap allocations are counted separately
/// by glibc and included in `in_use_bytes` here. Free bytes may already
/// have been returned to the kernel by `malloc_trim`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Allocator {
    pub in_use_bytes: u64,
    pub free_bytes: u64,
    pub arenas: Option<u64>,
}
