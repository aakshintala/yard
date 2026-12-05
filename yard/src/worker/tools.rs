//! A host's tools versions (`docs/design/worker.md`, section 9): one dir
//! per version under the worker's `tools` root, which the worker writes and
//! each job's link names.
//!
//! A version is named `<sha[..12]>-<delegate hash>`: the tools repo's
//! commit and the `delegate` copied in. It is staged under a dot name,
//! filled, then renamed into place whole, so a worker killed mid-install
//! leaves no version dir, and a version once in place is never written
//! again. `current` names the version of the highest deploy installed: it
//! links to `.deploys/<n>`, which links to the version, so its `n` is read
//! from the link itself and both move in one rename.

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::protocol::{ToolsAt, TreeEntry};

/// The link to the newest deploy's version.
pub const CURRENT: &str = "current";
/// The dir of one link per deploy number, `current`'s target.
const DEPLOYS: &str = ".deploys";
/// Where the worker records the tools repo and its `forbid` list, so a
/// version that is gone can be installed again after a restart.
const REPO: &str = ".repo";
/// The prefix of a version being staged.
const STAGING: &str = ".staging-";
/// How many versions GC keeps whatever names them.
pub const KEEP_NEWEST: usize = 3;

/// One install at a time per process: two deploys answered out of order
/// never write the same staging dir or race on `current`.
static INSTALL: Mutex<()> = Mutex::new(());

/// The version name for the tools repo at `sha` with `delegate`'s bytes.
pub fn version_name(sha: &str, delegate: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, delegate);
    let hash: String = digest.as_ref()[..4]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let short = &sha[..sha.len().min(12)];
    format!("{short}-{hash}")
}

/// The commit a version was installed from: its name up to the last `-`.
pub fn version_sha(version: &str) -> &str {
    version.rsplit_once('-').map_or(version, |(sha, _)| sha)
}

/// The `delegate` binary `configured` names: a path, or a bare name looked
/// up on `PATH`.
pub fn delegate_path(configured: &Path) -> Option<PathBuf> {
    if configured.components().count() > 1 {
        return Some(configured.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(configured))
        .find(|candidate| candidate.is_file())
}

/// The tree of the clone `clone` at `sha`: every blob and link, with its
/// mode. A commit the clone lacks is fetched from `origin` first.
/// Submodules are skipped.
pub fn tree(clone: &Path, sha: &str) -> Result<Vec<TreeEntry>, String> {
    let git = |args: &[&str]| -> Result<Vec<u8>, String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        if !out.status.success() {
            return Err(format!(
                "git {} in {}: {}",
                args.join(" "),
                clone.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(out.stdout)
    };
    let commit = format!("{sha}^{{commit}}");
    if git(&["cat-file", "-e", &commit]).is_err() {
        git(&["fetch", "--quiet", "origin"])?;
    }
    let full = git(&["rev-parse", "--verify", &commit])?;
    let full = String::from_utf8_lossy(&full).trim().to_string();
    let listed = git(&["ls-tree", "-r", "-z", "--full-tree", &full])?;
    let mut files = Vec::new();
    for record in listed.split(|byte| *byte == 0).filter(|r| !r.is_empty()) {
        let record = String::from_utf8_lossy(record);
        let Some((meta, path)) = record.split_once('\t') else {
            return Err(format!("git ls-tree: unexpected line {record:?}"));
        };
        let mut parts = meta.split(' ');
        let (mode, kind, object) = (parts.next(), parts.next(), parts.next());
        if let (Some(mode), Some("blob"), Some(object)) = (mode, kind, object) {
            files.push((path.to_string(), mode.to_string(), object.to_string()));
        }
    }
    let mut batch = Command::new("git")
        .arg("-C")
        .arg(clone)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("git cat-file --batch: {e}"))?;
    let mut input = batch.stdin.take().ok_or("git cat-file: no stdin")?;
    let objects: String = files.iter().map(|(_, _, o)| format!("{o}\n")).collect();
    let writer = std::thread::spawn(move || {
        let _ = input.write_all(objects.as_bytes());
    });
    let mut output = BufReader::new(batch.stdout.take().ok_or("git cat-file: no stdout")?);
    let mut entries = Vec::new();
    for (path, mode, _) in files {
        let mut header = String::new();
        output
            .read_line(&mut header)
            .map_err(|e| format!("git cat-file: {e}"))?;
        let size: usize = header
            .split_whitespace()
            .nth(2)
            .and_then(|size| size.parse().ok())
            .ok_or_else(|| format!("git cat-file: unexpected header {header:?}"))?;
        let mut data = vec![0; size + 1];
        output
            .read_exact(&mut data)
            .map_err(|e| format!("git cat-file: {e}"))?;
        data.pop();
        entries.push(TreeEntry {
            path,
            mode,
            data: STANDARD.encode(&data),
        });
    }
    let _ = writer.join();
    let _ = batch.wait();
    Ok(entries)
}

/// The worker's `tools` root.
pub struct Tools {
    root: PathBuf,
}

impl Tools {
    pub fn new(root: &Path) -> Tools {
        Tools {
            root: root.to_path_buf(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The dir of `version`.
    pub fn dir(&self, version: &str) -> PathBuf {
        self.root.join(version)
    }

    /// Whether `version` is installed.
    pub fn has(&self, version: &str) -> bool {
        valid_name(version) && self.dir(version).is_dir()
    }

    /// The version `current` names, and the deploy it was moved for.
    pub fn current(&self) -> Option<ToolsAt> {
        let deploy = read_link(&self.root.join(CURRENT))?;
        let n = deploy.file_name()?.to_str()?.parse().ok()?;
        let version = read_link(&self.root.join(&deploy))?;
        let version = version.file_name()?.to_str()?.to_string();
        Some(ToolsAt { version, n })
    }

    /// The tools repo and `forbid` list of the last deploy.
    pub fn repo(&self) -> Option<(String, Vec<String>)> {
        let text = fs::read_to_string(self.root.join(REPO)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Install `entries` with `delegate` as the version for `sha`, unless it
    /// is installed already, then move `current` to it for deploy `n` if
    /// `n` is the highest yet. Returns the version.
    pub fn install(
        &self,
        repo: &str,
        sha: &str,
        n: Option<u64>,
        entries: &[TreeEntry],
        delegate: &[u8],
        forbid: &[String],
    ) -> Result<String, String> {
        let _held = INSTALL.lock().unwrap_or_else(PoisonError::into_inner);
        let version = version_name(sha, delegate);
        let io = |what: &Path, e: std::io::Error| format!("{}: {e}", what.display());
        fs::create_dir_all(&self.root).map_err(|e| io(&self.root, e))?;
        write_atomic(
            &self.root.join(REPO),
            &serde_json::json!([repo, forbid]).to_string(),
        )
        .map_err(|e| io(&self.root.join(REPO), e))?;
        if !self.dir(&version).is_dir() {
            self.stage(&version, entries, delegate, forbid)?;
        }
        if let Some(n) = n {
            self.advance(&version, n)
                .map_err(|e| io(&self.root.join(CURRENT), e))?;
        }
        Ok(version)
    }

    /// Write `version` under a staging name, then rename it into place.
    fn stage(
        &self,
        version: &str,
        entries: &[TreeEntry],
        delegate: &[u8],
        forbid: &[String],
    ) -> Result<(), String> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let mut decoded = Vec::new();
        for entry in entries {
            let data = STANDARD
                .decode(&entry.data)
                .map_err(|e| format!("{}: {e}", entry.path))?;
            let path = Path::new(&entry.path);
            if path.is_absolute()
                || path
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                return Err(format!("{}: not a path inside the tree", entry.path));
            }
            if entry.path.starts_with("bin/")
                && let Some(found) = forbid.iter().find(|text| contains(&data, text.as_bytes()))
            {
                return Err(format!(
                    "{} holds {found:?}, which no file under bin/ may",
                    entry.path
                ));
            }
            decoded.push((entry, data));
        }
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let staging = self
            .root
            .join(format!("{STAGING}{}-{n}", std::process::id()));
        let written = (|| -> std::io::Result<()> {
            fs::create_dir(&staging)?;
            for (entry, data) in &decoded {
                let path = staging.join(&entry.path);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                if entry.mode == "120000" {
                    std::os::unix::fs::symlink(String::from_utf8_lossy(data).as_ref(), &path)?;
                    continue;
                }
                fs::write(&path, data)?;
                let mode = if entry.mode == "100755" { 0o755 } else { 0o644 };
                fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
            }
            let bin = staging.join("bin");
            fs::create_dir_all(&bin)?;
            let copied = bin.join("delegate");
            let _ = fs::remove_file(&copied);
            fs::write(&copied, delegate)?;
            fs::set_permissions(&copied, fs::Permissions::from_mode(0o755))?;
            fs::File::open(&staging)?.sync_all()?;
            fs::rename(&staging, self.dir(version))
        })();
        if let Err(error) = written {
            let _ = fs::remove_dir_all(&staging);
            // Another process's rename got there first: its version stands.
            if self.dir(version).is_dir() {
                return Ok(());
            }
            return Err(format!("installing {version}: {error}"));
        }
        Ok(())
    }

    /// Move `current` to `version` for deploy `n`, unless it already names
    /// deploy `n` or a later one. The link is replaced in one rename, so it
    /// resolves at every moment.
    pub fn advance(&self, version: &str, n: u64) -> std::io::Result<bool> {
        if self.current().is_some_and(|at| at.n >= n) {
            return Ok(false);
        }
        let deploys = self.root.join(DEPLOYS);
        fs::create_dir_all(&deploys)?;
        let deploy = deploys.join(n.to_string());
        replace_link(&Path::new("..").join(version), &deploy)?;
        replace_link(
            &Path::new(DEPLOYS).join(n.to_string()),
            &self.root.join(CURRENT),
        )?;
        Ok(true)
    }

    /// Remove what a worker killed mid-install left: every staging dir.
    pub fn clean_staging(&self) {
        let _held = INSTALL.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(STAGING) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    /// Every installed version, newest first.
    pub fn versions(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut found: Vec<(std::time::SystemTime, String)> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_str()?.to_string();
                let meta = fs::symlink_metadata(entry.path()).ok()?;
                (valid_name(&name) && meta.is_dir()).then_some((meta.modified().ok()?, name))
            })
            .collect();
        found.sort_by(|a, b| b.cmp(a));
        found.into_iter().map(|(_, name)| name).collect()
    }

    /// Remove each version no job in `in_use` names, keeping `current` and
    /// the newest [`KEEP_NEWEST`]. Returns what it removed.
    pub fn gc(&self, in_use: &HashSet<String>) -> Vec<String> {
        let _held = INSTALL.lock().unwrap_or_else(PoisonError::into_inner);
        let current = self.current().map(|at| at.version);
        let mut removed = Vec::new();
        for version in self.versions().into_iter().skip(KEEP_NEWEST) {
            if in_use.contains(&version) || current.as_ref() == Some(&version) {
                continue;
            }
            if fs::remove_dir_all(self.dir(&version)).is_ok() {
                removed.push(version);
            }
        }
        // A deploy link `current` does not name, to a version gone, goes too.
        let current_deploy = fs::read_link(self.root.join(CURRENT)).ok();
        if let Ok(entries) = fs::read_dir(self.root.join(DEPLOYS)) {
            for entry in entries.flatten() {
                let named = Path::new(DEPLOYS).join(entry.file_name());
                if current_deploy.as_deref() != Some(named.as_path()) && !entry.path().exists() {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        removed
    }

    /// What under the root a user `uid` in group `gid` can write, if
    /// anything: the root, a version or a dir in one.
    pub fn writable_by(&self, uid: u32, gid: u32) -> Option<PathBuf> {
        let writable = |meta: &fs::Metadata| {
            let mode = meta.mode();
            (meta.uid() == uid && mode & 0o200 != 0)
                || (meta.gid() == gid && mode & 0o020 != 0)
                || mode & 0o002 != 0
        };
        let mut stack = vec![self.root.clone()];
        while let Some(path) = stack.pop() {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if writable(&meta) {
                return Some(path);
            }
            if meta.is_dir()
                && let Ok(entries) = fs::read_dir(&path)
            {
                stack.extend(entries.flatten().map(|entry| entry.path()));
            }
        }
        None
    }
}

/// Whether `name` can name a version: no separator, and not a dot name.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains('/') && name != CURRENT
}

/// The target of the link `path`. macOS fails a lookup that meets a link
/// mid-rename with `EINVAL` for a moment, where Linux sees the old link or
/// the new: that is tried again.
fn read_link(path: &Path) -> Option<PathBuf> {
    for _ in 0..100 {
        match fs::read_link(path) {
            Err(error) if error.raw_os_error() == Some(libc::EINVAL) && path.exists() => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            read => return read.ok(),
        }
    }
    None
}

fn contains(data: &[u8], text: &[u8]) -> bool {
    !text.is_empty() && data.windows(text.len()).any(|window| window == text)
}

/// Make `link` a symlink to `target`, replacing any link there in one rename.
pub fn replace_link(target: &Path, link: &Path) -> std::io::Result<()> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let name = link.file_name().unwrap_or_default().to_string_lossy();
    let temp = link.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
    let _ = fs::remove_file(&temp);
    std::os::unix::fs::symlink(target, &temp)?;
    fs::rename(&temp, link).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, mode: &str, data: &str) -> TreeEntry {
        TreeEntry {
            path: path.to_string(),
            mode: mode.to_string(),
            data: STANDARD.encode(data),
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yard-tools-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn install_keeps_modes_and_adds_delegate() {
        let tools = Tools::new(&temp("modes"));
        let entries = [
            entry("bin/run", "100755", "#!/bin/sh\necho one\n"),
            entry("skills/a.md", "100644", "skill\n"),
            entry("bin/alias", "120000", "run"),
        ];
        let version = tools
            .install("o/t", &"a".repeat(40), Some(1), &entries, b"delegate", &[])
            .unwrap();
        let dir = tools.dir(&version);
        let mode = |path: &str| fs::metadata(dir.join(path)).unwrap().mode() & 0o777;
        assert_eq!(mode("bin/run"), 0o755);
        assert_eq!(mode("skills/a.md"), 0o644);
        assert_eq!(mode("bin/delegate"), 0o755);
        assert_eq!(
            fs::read_link(dir.join("bin/alias")).unwrap(),
            Path::new("run")
        );
        assert_eq!(fs::read(dir.join("bin/delegate")).unwrap(), b"delegate");
        assert_eq!(tools.current().unwrap().version, version);
        assert_eq!(tools.repo().unwrap().0, "o/t");
    }

    #[test]
    fn a_version_is_never_rewritten() {
        let tools = Tools::new(&temp("rewrite"));
        let sha = "b".repeat(40);
        let first = [entry("bin/x", "100755", "one")];
        let version = tools
            .install("o/t", &sha, Some(1), &first, b"d", &[])
            .unwrap();
        let second = [entry("bin/x", "100755", "two")];
        tools
            .install("o/t", &sha, Some(2), &second, b"d", &[])
            .unwrap();
        assert_eq!(
            fs::read_to_string(tools.dir(&version).join("bin/x")).unwrap(),
            "one"
        );
        assert_eq!(tools.current().unwrap().n, 2);
    }

    #[test]
    fn a_forbidden_string_under_bin_refuses_the_tree() {
        let tools = Tools::new(&temp("forbid"));
        let forbid = vec!["/home/".to_string()];
        let bad = [entry("bin/x", "100755", "cd /home/someone")];
        let refused = tools.install("o/t", &"c".repeat(40), Some(1), &bad, b"d", &forbid);
        assert!(refused.unwrap_err().contains("bin/x"));
        assert!(tools.versions().is_empty() && tools.current().is_none());
        // Outside bin/ it may.
        let fine = [entry("docs/x", "100644", "cd /home/someone")];
        assert!(
            tools
                .install("o/t", &"c".repeat(40), Some(1), &fine, b"d", &forbid)
                .is_ok()
        );
    }

    #[test]
    fn a_killed_install_leaves_no_version_dir() {
        let tools = Tools::new(&temp("killed"));
        // What a worker killed mid-install leaves: a staging dir, half full.
        let staging = tools.root().join(format!("{STAGING}999-0"));
        fs::create_dir_all(staging.join("bin")).unwrap();
        fs::write(staging.join("bin/x"), "half").unwrap();
        assert!(tools.versions().is_empty());
        assert!(tools.current().is_none());
        tools.clean_staging();
        assert!(!staging.exists());
        let entries = [entry("bin/x", "100755", "whole")];
        let version = tools
            .install("o/t", &"d".repeat(40), Some(1), &entries, b"d", &[])
            .unwrap();
        assert_eq!(tools.versions(), vec![version]);
    }

    #[test]
    fn deploys_answered_out_of_order_leave_current_at_the_later() {
        let tools = Tools::new(&temp("order"));
        let later = [entry("bin/x", "100755", "later")];
        let earlier = [entry("bin/x", "100755", "earlier")];
        let v2 = tools
            .install("o/t", &"2".repeat(40), Some(2), &later, b"d", &[])
            .unwrap();
        let v1 = tools
            .install("o/t", &"1".repeat(40), Some(1), &earlier, b"d", &[])
            .unwrap();
        assert!(tools.has(&v1));
        assert_eq!(tools.current().unwrap(), ToolsAt { version: v2, n: 2 });
    }

    /// Linux only: macOS fails a lookup through a link being renamed over
    /// with `EINVAL` for a moment, which [`Tools::current`] reads again.
    #[cfg(target_os = "linux")]
    #[test]
    fn current_resolves_at_every_moment_during_a_move() {
        let tools = Tools::new(&temp("resolves"));
        let a = [entry("bin/x", "100755", "a")];
        let b = [entry("bin/x", "100755", "b")];
        let va = tools
            .install("o/t", &"a".repeat(40), Some(1), &a, b"d", &[])
            .unwrap();
        let vb = tools
            .install("o/t", &"b".repeat(40), None, &b, b"d", &[])
            .unwrap();
        let root = tools.root().to_path_buf();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut reads = 0;
                while !stop.load(Ordering::SeqCst) {
                    let text =
                        fs::read_to_string(root.join("current/bin/x")).expect("current resolves");
                    assert!(text == "a" || text == "b");
                    reads += 1;
                }
                reads
            })
        };
        for n in 2..200 {
            let version = if n % 2 == 0 { &vb } else { &va };
            tools.advance(version, n).unwrap();
        }
        stop.store(true, Ordering::SeqCst);
        assert!(reader.join().unwrap() > 0);
    }

    #[test]
    fn current_reads_through_a_move() {
        let tools = Tools::new(&temp("reads"));
        let a = [entry("bin/x", "100755", "a")];
        let va = tools
            .install("o/t", &"a".repeat(40), Some(1), &a, b"d", &[])
            .unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = {
            let (stop, root) = (stop.clone(), tools.root().to_path_buf());
            std::thread::spawn(move || {
                let tools = Tools::new(&root);
                while !stop.load(Ordering::SeqCst) {
                    assert_eq!(tools.current().expect("current reads").version, va);
                }
            })
        };
        let va = tools.current().unwrap().version;
        for n in 2..300 {
            tools.advance(&va, n).unwrap();
        }
        stop.store(true, Ordering::SeqCst);
        reader.join().unwrap();
    }

    #[test]
    fn gc_keeps_current_the_newest_and_any_in_use() {
        let tools = Tools::new(&temp("gc"));
        let mut versions = Vec::new();
        for n in 1..=6u64 {
            let entries = [entry("bin/x", "100755", &n.to_string())];
            let sha = format!("{n}").repeat(40);
            versions.push(
                tools
                    .install("o/t", &sha, Some(n), &entries, b"d", &[])
                    .unwrap(),
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let in_use: HashSet<String> = [versions[0].clone()].into();
        let removed = tools.gc(&in_use);
        assert_eq!(removed, vec![versions[2].clone(), versions[1].clone()]);
        assert!(tools.has(&versions[0]), "a version in use is not removed");
        for kept in &versions[3..] {
            assert!(tools.has(kept));
        }
        assert_eq!(tools.current().unwrap().version, versions[5]);
    }

    #[test]
    fn writable_by_names_what_a_user_can_write() {
        let tools = Tools::new(&temp("writable"));
        let entries = [entry("bin/x", "100755", "x")];
        tools
            .install("o/t", &"e".repeat(40), Some(1), &entries, b"d", &[])
            .unwrap();
        // SAFETY: neither call can fail.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        assert!(tools.writable_by(uid, gid).is_some());
        assert_eq!(tools.writable_by(uid.wrapping_add(1), u32::MAX), None);
    }

    #[test]
    fn tree_reads_a_commit_with_its_modes() {
        let dir = temp("tree");
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin/run"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(dir.join("bin/run"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.join("README"), "hi").unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "one",
        ]);
        let sha = git(&["rev-parse", "HEAD"]);
        let mut entries = tree(&dir, &sha).unwrap();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(entries.len(), 2);
        assert_eq!(
            (entries[1].path.as_str(), entries[1].mode.as_str()),
            ("bin/run", "100755")
        );
        assert_eq!(STANDARD.decode(&entries[0].data).unwrap(), b"hi");
    }
}
