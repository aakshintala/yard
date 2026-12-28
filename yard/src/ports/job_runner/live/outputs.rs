//! Bounded helper output collection. All traversal is relative to opened
//! directories; no job-supplied symlink is followed. Transfer is separate.

use std::ffi::{CStr, CString, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use serde::{Deserialize, Serialize};

/// A manifest name must be one direct entry, never a path.
pub(crate) fn safe_output_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

pub(crate) const MANIFEST: &str = "output-manifest.json";

pub(crate) use super::super::OutputLimits;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub(crate) kept: Vec<Kept>,
    pub(crate) skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kept {
    pub(crate) name: String,
    pub(crate) size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Skipped {
    pub(crate) name: String,
    pub(crate) reason: String,
}

/// Called while constructing a fresh job directory, before launch.
pub(super) fn prepare(dir: &Path) -> io::Result<()> {
    fs::create_dir(dir.join("out"))
}

pub(super) fn root_identity(dir: &Path) -> io::Result<(u64, u64)> {
    let out = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir.join("out"))?;
    identity(&out)
}

fn open_at(root: &File, name: &CStr, flags: i32) -> io::Result<File> {
    // SAFETY: the root and C string live through the call. A successful fd
    // is owned by the returned File. O_NONBLOCK prevents FIFO opens hanging.
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn named(root: &File, name: &str, flags: i32) -> io::Result<File> {
    open_at(root, &CString::new(name)?, flags)
}

fn identity(file: &File) -> io::Result<(u64, u64)> {
    let meta = file.metadata()?;
    Ok((meta.dev(), meta.ino()))
}

fn names(dir: &File) -> io::Result<Vec<Vec<u8>>> {
    // fdopendir takes ownership, so hand it a separate descriptor.
    let copy = named(dir, ".", libc::O_RDONLY | libc::O_DIRECTORY)?;
    use std::os::fd::IntoRawFd;
    let fd = copy.into_raw_fd();
    // SAFETY: fd is an owned directory descriptor; closedir releases it.
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        unsafe {
            libc::close(fd);
        }
        return Err(io::Error::last_os_error());
    }
    let mut names = Vec::new();
    loop {
        // SAFETY: errno's thread-local pointer is valid on this thread.
        #[cfg(target_os = "linux")]
        let errno = unsafe { libc::__errno_location() };
        #[cfg(target_os = "macos")]
        let errno = unsafe { libc::__error() };
        unsafe {
            *errno = 0;
        }
        // SAFETY: stream remains open; copy the name before the next call.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            let error = unsafe { *errno };
            unsafe {
                libc::closedir(stream);
            }
            if error != 0 {
                return Err(io::Error::from_raw_os_error(error));
            }
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if name != b"." && name != b".." {
            names.push(name.to_vec());
        }
    }
    names.sort();
    Ok(names)
}

/// Collection is best-effort: a missing or replaced root is empty, and no
/// collection error changes the job's outcome. The hook exercises listing
/// races deterministically in tests, without timing or extra threads.
fn collect(
    root: &File,
    limits: &OutputLimits,
    expected: Option<(u64, u64)>,
    listed: impl FnOnce(),
) -> Manifest {
    expected
        .and_then(|expected| collect_inner(root, limits, expected, listed).ok())
        .unwrap_or_default()
}

fn collect_inner(
    root: &File,
    limits: &OutputLimits,
    expected: (u64, u64),
    listed: impl FnOnce(),
) -> io::Result<Manifest> {
    let out = named(root, "out", libc::O_RDONLY | libc::O_DIRECTORY)?;
    if identity(&out)? != expected {
        return Ok(Manifest::default());
    }
    let entries = names(&out)?;
    listed();
    let mut manifest = Manifest::default();
    let mut total = 0u64;
    let max = limits.mb.saturating_mul(1 << 20);
    for bytes in entries {
        let shown = OsString::from_vec(bytes.clone())
            .to_string_lossy()
            .into_owned();
        let name = match String::from_utf8(bytes.clone()) {
            Ok(name) => name,
            Err(_) => {
                manifest.skipped.push(Skipped {
                    name: shown,
                    reason: "bad name".into(),
                });
                continue;
            }
        };
        let result = inspect(
            &out,
            &CString::new(bytes)?,
            limits,
            max,
            total,
            manifest.kept.len() as u64,
        );
        match result {
            Ok(size) => {
                total += size;
                manifest.kept.push(Kept { name, size });
            }
            Err(reason) => manifest.skipped.push(Skipped {
                name,
                reason: reason.into(),
            }),
        }
    }
    // Detect both replacement before opening and replacement during listing
    // or reading. Files were only ever opened relative to the original fd.
    if identity(&named(root, "out", libc::O_RDONLY | libc::O_DIRECTORY)?)? != expected {
        return Ok(Manifest::default());
    }
    Ok(manifest)
}

fn inspect(
    out: &File,
    name: &CStr,
    limits: &OutputLimits,
    max: u64,
    total: u64,
    count: u64,
) -> Result<u64, &'static str> {
    // Inspect without following links first: symlinks and FIFOs are not
    // unreadable regular files. Inspect again after open to close the race.
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(
            out.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Err("unreadable");
    }
    let stat = unsafe { stat.assume_init() };
    if stat.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err("not a regular file");
    }
    let file = open_at(out, name, libc::O_RDONLY).map_err(|error| {
        if error.raw_os_error() == Some(libc::ELOOP) {
            "not a regular file"
        } else {
            "unreadable"
        }
    })?;
    let meta = file.metadata().map_err(|_| "unreadable")?;
    if !meta.is_file() {
        return Err("not a regular file");
    }
    // Read at most one byte beyond the cap: no unbounded allocation, and a
    // concurrently growing file cannot evade the per-file limit.
    let size = io::copy(&mut file.take(max.saturating_add(1)), &mut io::sink())
        .map_err(|_| "unreadable")?;
    if meta.len() > max || size > max {
        return Err("over file size");
    }
    if count >= limits.files {
        return Err("over file count");
    }
    if size
        > limits
            .total_mb
            .saturating_mul(1 << 20)
            .saturating_sub(total)
    {
        return Err("over total size");
    }
    Ok(size)
}

/// Persist before reporting completion, so scratch checkout cleanup
/// cannot precede collection. Stage 2 consumes this local manifest.
pub(super) fn finish(
    dir: &Path,
    limits: &OutputLimits,
    expected: Option<(u64, u64)>,
) -> io::Result<()> {
    finish_with_hook(dir, limits, expected, || {})
}

fn finish_with_hook(
    dir: &Path,
    limits: &OutputLimits,
    expected: Option<(u64, u64)>,
    before_rename: impl FnOnce(),
) -> io::Result<()> {
    let root = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir)?;
    let manifest = collect(&root, limits, expected, || {});
    // Publish whole: another result must never read half-written JSON.
    // Recollect rather than trust a manifest a job could have written.
    // renameat replaces a planted symlink itself, never its target.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = CString::new(format!(".output-manifest.{}.{n}.tmp", std::process::id()))?;
    let target = CString::new(MANIFEST)?;
    let mut file = open_at(&root, &temp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
    let result = (|| {
        serde_json::to_writer(&mut file, &manifest)?;
        file.flush()?;
        let path = dir.join(MANIFEST);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path)?,
            Ok(meta) if !meta.is_file() => fs::remove_file(&path)?,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        before_rename();
        // SAFETY: both names are valid C strings rooted at the job directory.
        if unsafe {
            libc::renameat(
                root.as_raw_fd(),
                temp.as_ptr(),
                root.as_raw_fd(),
                target.as_ptr(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    // SAFETY: only our temporary direct entry is removed, relative to root.
    unsafe {
        libc::unlinkat(root.as_raw_fd(), temp.as_ptr(), 0);
    }
    result
}

/// Read a kept local output without following replaced directories or entries.
pub(crate) fn read_local(dir: &Path, name: &str) -> io::Result<Vec<u8>> {
    if !safe_output_name(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid output name",
        ));
    }
    let root = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir)?;
    let out = named(&root, "out", libc::O_RDONLY | libc::O_DIRECTORY)?;
    let mut file = named(&out, name, libc::O_RDONLY)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
pub(crate) fn finish_for_test(dir: &Path, limits: &OutputLimits) -> io::Result<()> {
    finish(dir, limits, Some(root_identity(dir)?))
}

#[cfg(test)]
mod tests;
