//! The worker's own token: which file it registers with, and its rotation
//! (identities.md, amendment 2026-12-06). With fewer than [`ROTATE_DAYS`]
//! left the worker asks `yardd` for a replacement, writes it to
//! `<token_file>.next` and syncs it, registers with it, and only then renames
//! it over `token_file`. Each step can fail or the worker can die between
//! two: whichever file holds a live token registers next time, and the other
//! is left until one registers.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};

/// The days left at which the worker rotates its token: yardd's
/// [`crate::service::workers::WARN_DAYS`].
pub const ROTATE_DAYS: i64 = crate::service::workers::WARN_DAYS;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Whether a token expiring at `expires_at` (ms since the epoch) is due a
/// rotate at `now`.
pub fn due(expires_at: i64, now: i64) -> bool {
    expires_at - now < ROTATE_DAYS * DAY_MS
}

/// The file a rotate writes the new token to before it registers with it.
pub fn next_path(token_file: &Path) -> PathBuf {
    let mut name = token_file.file_name().unwrap_or_default().to_os_string();
    name.push(".next");
    token_file.with_file_name(name)
}

/// The trimmed token in `path`, or `None` when it cannot be read or is
/// empty.
pub fn read_token(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    Some(text.trim().to_string()).filter(|token| !token.is_empty())
}

/// The directory `token_file` is in.
pub fn dir_of(token_file: &Path) -> &Path {
    token_file
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// What the worker says as it starts when it cannot rotate: the directory
/// of its `token_file` is not its to write.
pub fn cannot_rotate(token_file: &Path) -> Option<String> {
    let dir = dir_of(token_file);
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else {
        return Some(format!(
            "cannot rotate: {} is not the worker's to write",
            dir.display()
        ));
    };
    // SAFETY: `path` is a valid C string for the call's duration.
    let writable = unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0;
    (!writable).then(|| {
        format!(
            "cannot rotate: {} is not the worker's to write",
            dir.display()
        )
    })
}

/// Sync `dir`, so a rename or a new file in it survives a crash.
pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

/// Write `token` to `<token_file>.next` with `token_file`'s mode (0600 when
/// it has none), and sync the file and its directory.
pub fn write_next(token_file: &Path, token: &str) -> std::io::Result<()> {
    let next = next_path(token_file);
    let mode = fs::metadata(token_file)
        .map(|meta| meta.permissions().mode() & 0o777)
        .unwrap_or(0o600);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(&next)?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.write_all(format!("{token}\n").as_bytes())?;
    file.sync_all()?;
    sync_dir(dir_of(token_file))
}

/// Held by each push while it uses the worker's token, and exclusively by a
/// rotate from before it asks for the new token until the worker has
/// registered with it and renamed it: a push waits for the rotate and then
/// takes the new token, and a rotate waits for the pushes in flight.
#[derive(Default)]
pub struct TokenGate {
    /// Pushes holding the gate, and whether a rotate holds it.
    state: Mutex<(u32, bool)>,
    changed: Condvar,
}

/// One push's hold on the gate, given up when dropped.
pub struct Holding<'a>(&'a TokenGate);

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.0 -= 1;
        self.0.changed.notify_all();
    }
}

impl TokenGate {
    fn lock(&self) -> std::sync::MutexGuard<'_, (u32, bool)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hold the gate for a push, once no rotate holds it.
    pub fn hold(&self) -> Holding<'_> {
        let mut state = self.lock();
        while state.1 {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.0 += 1;
        Holding(self)
    }

    /// Take the gate for a rotate, once no push holds it. Taking it again
    /// while a rotate holds it returns at once.
    pub fn begin(&self) {
        let mut state = self.lock();
        while state.0 > 0 {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.1 = true;
    }

    /// Give the gate up after a rotate, whether it held it or not.
    pub fn end(&self) {
        let mut state = self.lock();
        state.1 = false;
        self.changed.notify_all();
    }

    /// Whether a rotate holds the gate.
    pub fn rotating(&self) -> bool {
        self.lock().1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn next_sits_beside_the_token_file() {
        assert_eq!(
            next_path(Path::new("/var/lib/yard-worker/worker.token")),
            Path::new("/var/lib/yard-worker/worker.token.next")
        );
    }

    #[test]
    fn a_token_is_due_with_fewer_than_seven_days_left() {
        let now = 1_000_000_000_000;
        assert!(due(now + 6 * DAY_MS, now));
        assert!(!due(now + 7 * DAY_MS, now));
    }

    #[test]
    fn next_keeps_the_token_files_mode() {
        let dir = std::env::temp_dir().join(format!("yard-rotate-mode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("worker.token");
        fs::write(&file, "old\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
        write_next(&file, "new").unwrap();
        let next = next_path(&file);
        assert_eq!(read_token(&next).as_deref(), Some("new"));
        let mode = fs::metadata(&next).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o400);
        let _ = fs::remove_dir_all(&dir);
    }

    /// A push that comes while a rotate holds the gate waits for it, and
    /// takes the token the rotate left.
    #[test]
    fn a_push_during_a_rotate_waits_and_takes_the_new_token() {
        let gate = Arc::new(TokenGate::default());
        let token = Arc::new(Mutex::new("old".to_string()));
        gate.begin();
        let (pushing, held) = (gate.clone(), token.clone());
        let push = std::thread::spawn(move || {
            let _holding = pushing.hold();
            held.lock().unwrap().clone()
        });
        std::thread::sleep(Duration::from_millis(50));
        assert!(!push.is_finished(), "the push did not wait for the rotate");
        *token.lock().unwrap() = "new".to_string();
        gate.end();
        assert_eq!(push.join().unwrap(), "new");
    }

    /// A rotate waits for the pushes in flight.
    #[test]
    fn a_rotate_waits_for_the_pushes_in_flight() {
        let gate = Arc::new(TokenGate::default());
        let holding = gate.hold();
        let rotating = gate.clone();
        let rotate = std::thread::spawn(move || rotating.begin());
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            !rotate.is_finished(),
            "the rotate did not wait for the push"
        );
        drop(holding);
        rotate.join().unwrap();
        assert!(gate.rotating());
        gate.end();
    }

    #[test]
    fn a_dir_the_worker_cannot_write_says_it_cannot_rotate() {
        let dir = std::env::temp_dir().join(format!("yard-rotate-dir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("worker.token");
        assert_eq!(cannot_rotate(&file), None);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        let said = cannot_rotate(&file);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            said,
            Some(format!(
                "cannot rotate: {} is not the worker's to write",
                dir.display()
            ))
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
