//! Local filesystem and process observations below storage and host adapters.
//! No network, configured policy or orchestration belongs here.

use ring::digest::{SHA256, digest};
use std::path::Path;

/// SHA-256 of a token, as lowercase hex: what the store keeps.
pub fn hash(token: &str) -> String {
    digest(&SHA256, token.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// yardd's own effective uid.
pub fn own_uid() -> u32 {
    // SAFETY: geteuid takes nothing and cannot fail.
    unsafe { libc::geteuid() }
}

/// Free space on the disk holding `path`, in bytes, as an unprivileged
/// process can use it. A path not made yet is read at its nearest parent
/// that exists, the disk it will be made on; any other failure is `None`.
pub fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let mut probe = path;
    let stat = loop {
        let c_path = std::ffi::CString::new(probe.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c_path` is a NUL-terminated string and `stat` a writable
        // statvfs the call fills.
        if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } == 0 {
            break stat;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::NotFound {
            return None;
        }
        probe = probe
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())?;
    };
    Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

/// The bytes a run wrote, from its `log`: the harness's own stream or event
/// log beside it (`stdout`, `events.jsonl`), the larger, since `log` itself
/// holds only the final text. The log's own size when neither is there;
/// `None` when nothing can be read.
pub(crate) fn transcript_bytes(log: &str) -> Option<u64> {
    let len = |path: &std::path::Path| std::fs::metadata(path).ok().map(|meta| meta.len());
    let dir = std::path::Path::new(log).parent();
    let stream = dir
        .into_iter()
        .flat_map(|dir| [dir.join("stdout"), dir.join("events.jsonl")])
        .filter_map(|path| len(&path))
        .max();
    stream.or_else(|| len(std::path::Path::new(log)))
}
