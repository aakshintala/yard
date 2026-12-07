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
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::protocol::{ToolsAt, TreeEntry};
use crate::ports::git::live::LiveGit;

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
/// mode. The clone must hold the commit already: it is fetched through the
/// host's authenticated git, [`LiveGit::have_commit`], never by a bare `git`
/// here. Submodules are skipped.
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

/// [`tree`] of `repo` under `clones` at `sha`, after `git` made sure the
/// clone holds the commit.
pub fn tree_of(
    git: &LiveGit,
    clones: &Path,
    repo: &str,
    sha: &str,
) -> Result<Vec<TreeEntry>, String> {
    git.have_commit(repo, sha).map_err(|e| e.to_string())?;
    tree(&clones.join(repo), sha)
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
        // A version is named by the first 12 characters of the commit, so a
        // shorter abbreviation would name it differently from the full hash.
        if sha.len() < 12 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!(
                "{sha:?} is not a commit hash of at least 12 hex characters"
            ));
        }
        let _held = INSTALL.lock().unwrap_or_else(PoisonError::into_inner);
        let version = version_name(sha, delegate);
        let io = |what: &Path, e: std::io::Error| format!("{}: {e}", what.display());
        ensure_dir(&self.root).map_err(|e| io(&self.root, e))?;
        write_atomic(
            &self.root.join(REPO),
            &serde_json::json!([repo, forbid]).to_string(),
        )
        .map_err(|e| io(&self.root.join(REPO), e))?;
        // Checked whether or not the version is there: `forbid` may have
        // grown since it was installed, and the version `current` is moved to
        // must pass the list the deploy carries.
        let decoded = vet(entries, delegate, forbid)?;
        if !self.dir(&version).is_dir() {
            self.stage(&version, &decoded, delegate)?;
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
        decoded: &[(&TreeEntry, Vec<u8>)],
        delegate: &[u8],
    ) -> Result<(), String> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let staging = self
            .root
            .join(format!("{STAGING}{}-{n}", std::process::id()));
        let written = (|| -> std::io::Result<()> {
            make_dir(&staging)?;
            for (entry, data) in decoded {
                let path = staging.join(&entry.path);
                if let Some(parent) = path.parent() {
                    make_dirs(&staging, parent)?;
                }
                if entry.mode == "120000" {
                    std::os::unix::fs::symlink(String::from_utf8_lossy(data).as_ref(), &path)?;
                    continue;
                }
                let mode = if entry.mode == "100755" { 0o755 } else { 0o644 };
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(mode)
                    .open(&path)?;
                file.write_all(data)?;
                // The umask does not narrow what git says the mode is.
                fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
            }
            // `bin/` is the tree's own dir: a link there would send the
            // copy of `delegate` through it.
            let bin = staging.join("bin");
            make_dirs(&staging, &bin)?;
            let copied = bin.join("delegate");
            let _ = fs::remove_file(&copied);
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o755)
                .open(&copied)?;
            file.write_all(delegate)?;
            fs::set_permissions(&copied, fs::Permissions::from_mode(0o755))?;
            fs::File::open(&staging)?.sync_all()?;
            #[cfg(test)]
            tests::mid_install(&staging);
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
        ensure_dir(&deploys)?;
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

    /// What under the root a user `uid`, whose groups are `groups` (the
    /// primary one and each other it belongs to), can write, if anything:
    /// the root, a version or a dir in one. The root is resolved first and
    /// a link under it is followed once, so a root that is itself a link, or
    /// a link out to a dir the user can write, is found. A root that cannot
    /// be resolved is an error: it is not known to be unwritable.
    pub fn writable_by(&self, uid: u32, groups: &[u32]) -> Result<Option<PathBuf>, String> {
        let writable = |meta: &fs::Metadata| {
            let mode = meta.mode();
            (meta.uid() == uid && mode & 0o200 != 0)
                || (groups.contains(&meta.gid()) && mode & 0o020 != 0)
                || mode & 0o002 != 0
        };
        let root = fs::canonicalize(&self.root)
            .map_err(|e| format!("{}: cannot be resolved: {e}", self.root.display()))?;
        let root_dir = root.clone();
        let mut stack = vec![root];
        while let Some(path) = stack.pop() {
            let meta =
                fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            if meta.file_type().is_symlink() {
                // Where it goes is judged as it stands; a dangling link has
                // nothing to write.
                if let Ok(target) = fs::metadata(&path)
                    && writable(&target)
                {
                    return Ok(Some(path));
                }
                continue;
            }
            if writable(&meta) {
                return Ok(Some(path));
            }
            if meta.is_dir() {
                let entries =
                    fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                stack.extend(entries.flatten().map(|entry| entry.path()));
            }
        }
        // Every dir above the root, as written and as resolved: whoever can
        // write one can rename what is below it and put a tools dir of its
        // own there. A dir others can write is no risk with the sticky bit,
        // which stops them renaming what is not theirs.
        let written =
            std::path::absolute(&self.root).map_err(|e| format!("{}: {e}", self.root.display()))?;
        for start in [&written, &root_dir] {
            for below in start.ancestors() {
                let Some(dir) = below.parent().filter(|dir| !dir.as_os_str().is_empty()) else {
                    continue;
                };
                let meta = fs::metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                let entry =
                    fs::symlink_metadata(below).map_err(|e| format!("{}: {e}", below.display()))?;
                let sticky = meta.mode() & 0o1000 != 0;
                let theirs = meta.uid() == uid || entry.uid() == uid;
                if writable(&meta) && (!sticky || theirs) {
                    return Ok(Some(dir.to_path_buf()));
                }
            }
        }
        Ok(None)
    }
}

/// Decode `entries` and refuse a tree that cannot be installed: a path that
/// leaves it, a link that leaves it, or a file a `bin/` entry runs that holds
/// a `forbid` string. The program copied in is under `bin/` too.
fn vet<'a>(
    entries: &'a [TreeEntry],
    delegate: &[u8],
    forbid: &[String],
) -> Result<Vec<(&'a TreeEntry, Vec<u8>)>, String> {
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
        if entry.mode == "120000" {
            let target = String::from_utf8_lossy(&data);
            if !stays_inside(path, Path::new(target.as_ref())) {
                return Err(format!(
                    "{} links to {target}, which leaves the tree",
                    entry.path
                ));
            }
        }
        decoded.push((entry, data));
    }
    refuse_forbidden_under_bin(&decoded, forbid)?;
    refuse_forbidden("bin/delegate", delegate, forbid)?;
    Ok(decoded)
}

/// Refuse the tree when a file a `bin/` entry names holds a `forbid` string:
/// the entry's own bytes, or for a link, the file or files it resolves to in
/// the tree, through any chain of links. `bin/run -> ../lib/run` is as much
/// `bin/run` as a file there.
fn refuse_forbidden_under_bin(
    decoded: &[(&TreeEntry, Vec<u8>)],
    forbid: &[String],
) -> Result<(), String> {
    if forbid.is_empty() {
        return Ok(());
    }
    let links: std::collections::HashMap<&str, String> = decoded
        .iter()
        .filter(|(entry, _)| entry.mode == "120000")
        .map(|(entry, data)| {
            (
                entry.path.as_str(),
                String::from_utf8_lossy(data).into_owned(),
            )
        })
        .collect();
    let mut queue: Vec<&str> = decoded
        .iter()
        .map(|(entry, _)| entry.path.as_str())
        .filter(|path| path.starts_with("bin/"))
        .collect();
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(named) = queue.pop() {
        if !seen.insert(named) {
            continue;
        }
        // A link that does not resolve inside the tree runs nothing in it.
        let Some(target) = resolve(&links, named) else {
            continue;
        };
        let under = format!("{target}/");
        for (entry, data) in decoded {
            if entry.path != target && !entry.path.starts_with(&under) {
                continue;
            }
            if entry.mode == "120000" {
                queue.push(entry.path.as_str());
            } else if let Err(reason) = refuse_forbidden(&entry.path, data, forbid) {
                return Err(match named == entry.path {
                    true => reason,
                    false => format!("{named} runs {reason}"),
                });
            }
        }
    }
    Ok(())
}

/// Where `path` goes in a tree with the links `links` (path to target),
/// following a link at any part of it, the last included. `None` for a
/// loop, or a path that climbs out.
fn resolve(links: &std::collections::HashMap<&str, String>, path: &str) -> Option<String> {
    let mut path = path.to_string();
    'again: for _ in 0..64 {
        let parts: Vec<&str> = path.split('/').collect();
        for end in 1..=parts.len() {
            let prefix = parts[..end].join("/");
            let Some(target) = links.get(prefix.as_str()) else {
                continue;
            };
            let mut joined: Vec<&str> = parts[..end - 1].to_vec();
            joined.extend(target.split('/'));
            joined.extend(&parts[end..]);
            let mut stack: Vec<&str> = Vec::new();
            for part in joined {
                match part {
                    "" | "." => {}
                    ".." => {
                        stack.pop()?;
                    }
                    name => stack.push(name),
                }
            }
            path = stack.join("/");
            continue 'again;
        }
        return Some(path);
    }
    None
}

/// The groups the user `uid`, whose primary group is `gid`, belongs to.
pub fn groups_of(uid: u32, gid: u32) -> Vec<u32> {
    let mut groups = vec![gid];
    // SAFETY: `getpwuid_r` fills `passwd` and `buffer`, which outlive the
    // reads of `name` below; `getgrouplist` reads the NUL-terminated name
    // and writes at most `count` entries into `found`, `count` being updated
    // to how many there are when the buffer is too small.
    unsafe {
        let mut passwd: libc::passwd = std::mem::zeroed();
        let mut buffer = vec![0 as libc::c_char; 4096];
        let mut found_user: *mut libc::passwd = std::ptr::null_mut();
        if libc::getpwuid_r(
            uid,
            &mut passwd,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found_user,
        ) != 0
            || found_user.is_null()
        {
            return groups;
        }
        let mut count: libc::c_int = 64;
        let mut found: Vec<libc::gid_t> = vec![0; count as usize];
        let mut result = libc::getgrouplist(
            passwd.pw_name,
            gid as _,
            found.as_mut_ptr().cast(),
            &mut count,
        );
        if result < 0 && count > 0 {
            found = vec![0; count as usize];
            result = libc::getgrouplist(
                passwd.pw_name,
                gid as _,
                found.as_mut_ptr().cast(),
                &mut count,
            );
        }
        if result >= 0 {
            groups.extend(found.into_iter().take(count.max(0) as usize));
        }
    }
    groups.sort_unstable();
    groups.dedup();
    groups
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

/// Whether the link at `path` (relative to the tree's root) to `target`
/// names a place inside the tree: a relative target of `..` parts that never
/// climb above the root, then names. A `..` after a name is refused: the name
/// may be another link, and `e/..` of a link `e -> .` is above the root while
/// reading as inside it. With the climb first, every part resolves from a
/// real dir of the tree, and a link met on the way down is held to the same
/// rule.
fn stays_inside(path: &Path, target: &Path) -> bool {
    use std::path::Component;
    let mut depth = path.components().count().saturating_sub(1) as i64;
    let mut descended = false;
    for part in target.components() {
        match part {
            Component::Normal(_) => {
                depth += 1;
                descended = true;
            }
            Component::CurDir => {}
            Component::ParentDir if descended => return false,
            Component::ParentDir => depth -= 1,
            _ => return false,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

/// The mode of every dir the worker makes under `tools`: the lane's user
/// reads and enters it, and writes nothing in it. Set outright, since the
/// umask of the worker's service would otherwise decide: `0002` leaves a dir
/// the lane's group can write, `0077` one the lane's user cannot read.
const DIR_MODE: u32 = 0o755;

/// The mode of a file the worker writes under `tools` outside a tree.
const FILE_MODE: u32 = 0o644;

/// Make the one dir `path`, with [`DIR_MODE`] whatever the umask says.
fn make_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(DIR_MODE))
}

/// Make `path` and any parents it lacks if it is not there, and give `path`
/// itself [`DIR_MODE`] when this made it. A dir already there is the
/// owner's and keeps its mode.
fn ensure_dir(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(DIR_MODE))
}

/// Make `dir` under `root`, refusing a part of it that is a link: a write
/// under it would land wherever the link goes.
fn make_dirs(root: &Path, dir: &Path) -> std::io::Result<()> {
    let relative = dir.strip_prefix(root).unwrap_or(dir);
    let mut at = root.to_path_buf();
    for part in relative.components() {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(std::io::Error::other(format!(
                    "{} is a link or file in the tree, not a dir",
                    at.display()
                )));
            }
            Err(_) => make_dir(&at)?,
        }
    }
    Ok(())
}

/// Refuse `data`, the bytes of `name` under `bin/`, when it holds a `forbid`
/// string.
fn refuse_forbidden(name: &str, data: &[u8], forbid: &[String]) -> Result<(), String> {
    match forbid.iter().find(|text| contains(data, text.as_bytes())) {
        Some(found) => Err(format!(
            "{name} holds {found:?}, which no file under bin/ may"
        )),
        None => Ok(()),
    }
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
    fs::set_permissions(&temp, fs::Permissions::from_mode(FILE_MODE))?;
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

    /// A dir of the test's own, removed when the guard drops, pass or fail.
    fn temp(name: &str) -> crate::testing::TempDir {
        crate::testing::TempDir::new("tools", name)
    }

    #[test]
    fn install_keeps_modes_and_adds_delegate() {
        let scratch = temp("modes");
        let tools = Tools::new(&scratch);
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

    /// Every dir an install makes is `0755` and every file it writes outside
    /// a tree `0644`, whatever the umask of the worker's service is: `0002`
    /// would leave dirs the lane's group can write, `0077` ones its user
    /// cannot read. The umask is process-wide and tests run in threads, so
    /// each is tried in a process of its own: this test starts the test
    /// binary on [`dir_modes_under_the_umask_of_the_environment`] per umask.
    #[test]
    fn installed_dirs_are_readable_and_not_writable_under_any_umask() {
        let exe = std::env::current_exe().unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let child = format!("{module}::dir_modes_under_the_umask_of_the_environment");
        for umask in ["002", "077", "000"] {
            let out = Command::new(&exe)
                .args(["--exact", child.as_str(), "--test-threads=1"])
                .env(UMASK_CHILD, umask)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "umask {umask}: {text}");
            assert!(
                text.contains("1 passed"),
                "umask {umask} ran nothing: {text}"
            );
        }
    }

    /// What the test above sets in the child it starts: the umask, in octal.
    const UMASK_CHILD: &str = "YARD_TEST_TOOLS_UMASK_CHILD";

    /// The child of the test above. Without [`UMASK_CHILD`] it passes at once.
    #[test]
    fn dir_modes_under_the_umask_of_the_environment() {
        let Ok(umask) = std::env::var(UMASK_CHILD) else {
            return;
        };
        let umask = u32::from_str_radix(&umask, 8).unwrap();
        // SAFETY: umask takes an integer and cannot fail; this process runs
        // this test alone.
        unsafe { libc::umask(umask as libc::mode_t) };
        // A root that does not exist yet, so the install makes it.
        let scratch = temp("umask");
        let root = scratch.join("tools");
        let tools = Tools::new(&root);
        let entries = [
            entry("bin/run", "100755", "x"),
            entry("lib/deep/a.md", "100644", "y"),
        ];
        let version = tools
            .install("o/t", &"a".repeat(40), Some(1), &entries, b"d", &[])
            .unwrap();
        let mut seen = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(path) = stack.pop() {
            let meta = fs::symlink_metadata(&path).unwrap();
            let mode = meta.mode() & 0o7777;
            if meta.is_dir() {
                assert_eq!(mode, 0o755, "umask {umask:o}: {}", path.display());
                for entry in fs::read_dir(&path).unwrap().flatten() {
                    stack.push(entry.path());
                }
            } else if meta.is_file() {
                assert!(
                    mode == 0o755 || mode == 0o644,
                    "umask {umask:o}: {} is {mode:o}",
                    path.display()
                );
            }
            seen.push(path);
        }
        // The root, `.deploys`, the version, `bin`, `lib`, `lib/deep`.
        assert!(seen.contains(&root.join(DEPLOYS)));
        assert!(seen.contains(&tools.dir(&version).join("lib/deep")));
        assert_eq!(fs::metadata(root.join(REPO)).unwrap().mode() & 0o777, 0o644);
    }

    #[test]
    fn an_abbreviation_shorter_than_a_version_name_is_refused() {
        let scratch = temp("short-sha");
        let tools = Tools::new(&scratch);
        let entries = [entry("bin/x", "100755", "x")];
        let refused = tools
            .install("o/t", "abc1234", Some(1), &entries, b"d", &[])
            .unwrap_err();
        assert!(refused.contains("at least 12"), "{refused}");
        assert!(tools.versions().is_empty());
        // 12 or more name the same version the full hash does.
        let full = "0123456789abcdef0123456789abcdef01234567";
        let named = tools
            .install("o/t", &full[..12], Some(1), &entries, b"d", &[])
            .unwrap();
        assert_eq!(named, version_name(full, b"d"));
    }

    #[test]
    fn a_version_is_never_rewritten() {
        let scratch = temp("rewrite");
        let tools = Tools::new(&scratch);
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
        let scratch = temp("forbid");
        let tools = Tools::new(&scratch);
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

    type Hook = Box<dyn Fn(&Path)>;

    thread_local! {
        static MID_INSTALL: std::cell::RefCell<Option<Hook>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Called by [`Tools::stage`] once it has written the whole tree and
    /// before it renames it into place: what a test interrupts.
    pub(super) fn mid_install(staging: &Path) {
        MID_INSTALL.with(|hook| {
            if let Some(hook) = hook.borrow().as_ref() {
                hook(staging);
            }
        });
    }

    /// The installer itself is stopped where a kill would stop it: after the
    /// tree is written and before it is renamed into place.
    #[test]
    fn a_killed_install_leaves_no_version_dir() {
        let scratch = temp("killed");
        let tools = Tools::new(&scratch);
        let entries = [entry("bin/x", "100755", "whole")];
        let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
        let at = seen.clone();
        let root = tools.root().to_path_buf();
        MID_INSTALL.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |staging| {
                // The staged tree is whole and is not a version: no version
                // dir exists to be read, and `current` names none.
                let versions = Tools::new(&root).versions();
                *at.borrow_mut() = Some((staging.join("bin/x").exists(), versions));
                panic!("killed");
            }));
        });
        let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tools.install("o/t", &"d".repeat(40), Some(1), &entries, b"d", &[])
        }));
        MID_INSTALL.with(|hook| *hook.borrow_mut() = None);
        assert!(killed.is_err(), "the install was interrupted");
        let (written, versions) = seen.take().expect("the installer reached the hook");
        assert!(written && versions.is_empty());
        // After the kill: still no version, no `current`, and the leftover
        // staging dir is cleared at the next start.
        assert!(tools.versions().is_empty());
        assert!(tools.current().is_none());
        let staging = |tools: &Tools| {
            fs::read_dir(tools.root())
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(STAGING))
                .count()
        };
        assert_eq!(staging(&tools), 1);
        tools.clean_staging();
        assert_eq!(staging(&tools), 0);
        let version = tools
            .install("o/t", &"d".repeat(40), Some(1), &entries, b"d", &[])
            .unwrap();
        assert_eq!(tools.versions(), vec![version]);
    }

    /// A link in the tree to a version already installed, named as `bin`,
    /// would send the copy of `delegate` into that version.
    #[test]
    fn a_tree_cannot_reach_an_installed_version_through_a_link() {
        let scratch = temp("links");
        let tools = Tools::new(&scratch);
        let first = [entry("bin/x", "100755", "first")];
        let installed = tools
            .install(
                "o/t",
                &"1".repeat(40),
                Some(1),
                &first,
                b"delegate one",
                &[],
            )
            .unwrap();
        let before = fs::read(tools.dir(&installed).join("bin/delegate")).unwrap();
        let sneaky = [entry("bin", "120000", &format!("../{installed}/bin"))];
        let refused = tools
            .install(
                "o/t",
                &"2".repeat(40),
                Some(2),
                &sneaky,
                b"delegate two",
                &[],
            )
            .unwrap_err();
        assert!(refused.contains("leaves the tree"), "{refused}");
        assert_eq!(
            fs::read(tools.dir(&installed).join("bin/delegate")).unwrap(),
            before,
            "an installed version was written through the link"
        );
        // A link inside the tree is fine, but not as `bin` itself.
        let inside = [
            entry("lib/real", "100644", "x"),
            entry("bin", "120000", "lib"),
        ];
        let refused = tools
            .install(
                "o/t",
                &"3".repeat(40),
                Some(3),
                &inside,
                b"delegate three",
                &[],
            )
            .unwrap_err();
        assert!(refused.contains("not a dir"), "{refused}");
        assert!(!tools.dir(&installed).join("bin/delegate").is_symlink());
        assert_eq!(tools.versions(), vec![installed]);
        // An absolute link, and a file under a link the tree names, are refused.
        for bad in [
            vec![entry("a", "120000", "/etc")],
            vec![entry("a", "120000", "."), entry("a/b", "100644", "x")],
        ] {
            let sha = "4".repeat(40);
            assert!(
                tools
                    .install("o/t", &sha, Some(4), &bad, b"d", &[])
                    .is_err()
            );
        }
        // A `..` after a name can leave through a link: `e` is the root, so
        // `e/..` is above it.
        let sha = "7".repeat(40);
        let escape = [entry("e", "120000", "."), entry("l", "120000", "e/..")];
        let refused = tools
            .install("o/t", &sha, Some(4), &escape, b"d", &[])
            .unwrap_err();
        assert!(refused.contains("leaves the tree"), "{refused}");
        // One that stays inside is kept.
        let fine = [entry("bin/x", "100755", "x"), entry("bin/y", "120000", "x")];
        let version = tools
            .install("o/t", &"5".repeat(40), Some(5), &fine, b"d", &[])
            .unwrap();
        assert_eq!(
            fs::read_link(tools.dir(&version).join("bin/y")).unwrap(),
            Path::new("x")
        );
    }

    /// The program copied in is under `bin/` too.
    #[test]
    fn a_forbidden_string_in_the_delegate_refuses_the_tree() {
        let scratch = temp("forbid-delegate");
        let tools = Tools::new(&scratch);
        let forbid = vec!["/home/".to_string()];
        let entries = [entry("bin/x", "100755", "fine")];
        let refused = tools
            .install(
                "o/t",
                &"6".repeat(40),
                Some(1),
                &entries,
                b"#!/bin/sh\ncd /home/someone\n",
                &forbid,
            )
            .unwrap_err();
        assert!(refused.contains("bin/delegate"), "{refused}");
        assert!(tools.versions().is_empty() && tools.current().is_none());
    }

    /// A link under `bin/` runs the file it names: that file is held to the
    /// list too, through a link to a dir, a chain of links and a link in the
    /// dir it names.
    #[test]
    fn a_forbidden_string_in_a_file_a_bin_link_runs_refuses_the_tree() {
        let forbid = vec!["/home/".to_string()];
        let bad = "cd /home/someone";
        let cases: [(&str, Vec<TreeEntry>); 4] = [
            (
                "a link to a file",
                vec![
                    entry("bin/run", "120000", "../lib/run"),
                    entry("lib/run", "100755", bad),
                ],
            ),
            (
                "a link through a link to a dir",
                vec![
                    entry("l", "120000", "lib"),
                    entry("bin/run", "120000", "../l/run"),
                    entry("lib/run", "100755", bad),
                ],
            ),
            (
                "a link to a dir",
                vec![
                    entry("bin/sub", "120000", "../lib"),
                    entry("lib/run", "100755", bad),
                ],
            ),
            (
                "a link in the dir a link names",
                vec![
                    entry("bin/sub", "120000", "../lib"),
                    entry("lib/run", "120000", "../deep/run"),
                    entry("deep/run", "100755", bad),
                ],
            ),
        ];
        for (n, (what, entries)) in cases.iter().enumerate() {
            let scratch = temp(&format!("forbid-link-{n}"));
            let tools = Tools::new(&scratch);
            let refused = tools
                .install("o/t", &"c".repeat(40), Some(1), entries, b"d", &forbid)
                .expect_err(what);
            assert!(refused.contains("/home/"), "{what}: {refused}");
            assert!(tools.versions().is_empty() && tools.current().is_none());
        }
        // The same links to a clean file, and a bad file `bin/` reaches
        // nothing of, are fine.
        let scratch = temp("forbid-link-fine");
        let tools = Tools::new(&scratch);
        let fine = [
            entry("bin/run", "120000", "../lib/run"),
            entry("lib/run", "100755", "echo hi"),
            entry("docs/notes", "100644", bad),
        ];
        assert!(
            tools
                .install("o/t", &"c".repeat(40), Some(1), &fine, b"d", &forbid)
                .is_ok()
        );
    }

    /// A version that is installed already is held to the `forbid` list of
    /// the deploy that names it again.
    #[test]
    fn an_installed_version_is_held_to_a_forbid_list_that_grew() {
        let scratch = temp("forbid-grew");
        let tools = Tools::new(&scratch);
        let sha = "c".repeat(40);
        let entries = [entry("bin/x", "100755", "cd /home/someone")];
        let version = tools
            .install("o/t", &sha, Some(1), &entries, b"d", &[])
            .unwrap();
        let forbid = vec!["/home/".to_string()];
        let refused = tools
            .install("o/t", &sha, Some(2), &entries, b"d", &forbid)
            .unwrap_err();
        assert!(refused.contains("bin/x"), "{refused}");
        assert_eq!(tools.current().unwrap().n, 1, "current moved");
        assert!(tools.has(&version));
    }

    #[test]
    fn deploys_answered_out_of_order_leave_current_at_the_later() {
        let scratch = temp("order");
        let tools = Tools::new(&scratch);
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

    /// Move `current` to each version in turn, starting at deploy 2, until
    /// `reads`, which a reader thread counts, has grown by `ENOUGH` since
    /// the first move: the moves overlap that many reads however the
    /// threads are scheduled, and there are never none.
    fn move_while_read(tools: &Tools, versions: [&str; 2], reads: &AtomicUsize) {
        const ENOUGH: usize = 50;
        let start = reads.load(Ordering::SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut n = 2;
        while reads.load(Ordering::SeqCst) < start + ENOUGH {
            assert!(
                std::time::Instant::now() < deadline,
                "the reader made no progress during {n} moves"
            );
            tools.advance(versions[(n % 2) as usize], n).unwrap();
            n += 1;
        }
    }

    /// Run `read` on a thread until told to stop. Returns once it has read
    /// once, so a move that follows has a reader to meet; the thread's
    /// count of reads is shared, and what the join returns.
    fn reader(
        read: impl Fn() + Send + 'static,
    ) -> (
        std::sync::Arc<AtomicUsize>,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<usize>,
    ) {
        let reads = std::sync::Arc::new(AtomicUsize::new(0));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (count, halt) = (reads.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !halt.load(Ordering::SeqCst) {
                read();
                count.fetch_add(1, Ordering::SeqCst);
            }
            count.load(Ordering::SeqCst)
        });
        while reads.load(Ordering::SeqCst) == 0 {
            assert!(!thread.is_finished(), "the reader ended before it read");
            std::thread::yield_now();
        }
        (reads, stop, thread)
    }

    /// Linux only: macOS fails a lookup through a link being renamed over
    /// with `EINVAL` for a moment, which [`Tools::current`] reads again.
    #[cfg(target_os = "linux")]
    #[test]
    fn current_resolves_at_every_moment_during_a_move() {
        let scratch = temp("resolves");
        let tools = Tools::new(&scratch);
        let a = [entry("bin/x", "100755", "a")];
        let b = [entry("bin/x", "100755", "b")];
        let va = tools
            .install("o/t", &"a".repeat(40), Some(1), &a, b"d", &[])
            .unwrap();
        let vb = tools
            .install("o/t", &"b".repeat(40), None, &b, b"d", &[])
            .unwrap();
        let path = tools.root().join("current/bin/x");
        let (reads, stop, thread) = reader(move || {
            let text = fs::read_to_string(&path).expect("current resolves");
            assert!(text == "a" || text == "b");
        });
        move_while_read(&tools, [&va, &vb], &reads);
        stop.store(true, Ordering::SeqCst);
        assert!(thread.join().unwrap() >= 50);
    }

    #[test]
    fn current_reads_through_a_move() {
        let scratch = temp("reads");
        let tools = Tools::new(&scratch);
        let a = [entry("bin/x", "100755", "a")];
        let b = [entry("bin/x", "100755", "b")];
        let va = tools
            .install("o/t", &"a".repeat(40), Some(1), &a, b"d", &[])
            .unwrap();
        let vb = tools
            .install("o/t", &"b".repeat(40), None, &b, b"d", &[])
            .unwrap();
        let root = tools.root().to_path_buf();
        let (reads, stop, thread) = reader(move || {
            assert!(Tools::new(&root).current().is_some(), "current reads");
        });
        move_while_read(&tools, [&va, &vb], &reads);
        stop.store(true, Ordering::SeqCst);
        assert!(thread.join().unwrap() >= 50);
    }

    #[test]
    fn gc_keeps_current_the_newest_and_any_in_use() {
        let scratch = temp("gc");
        let tools = Tools::new(&scratch);
        let mut versions = Vec::new();
        for n in 1..=6u64 {
            let entries = [entry("bin/x", "100755", &n.to_string())];
            let sha = format!("{n}").repeat(40);
            let version = tools
                .install("o/t", &sha, Some(n), &entries, b"d", &[])
                .unwrap();
            // Installed in order, whatever the clock says.
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000 * n);
            fs::File::open(tools.dir(&version))
                .unwrap()
                .set_modified(at)
                .unwrap();
            versions.push(version);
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
        let scratch = temp("writable");
        let tools = Tools::new(&scratch);
        let entries = [entry("bin/x", "100755", "x")];
        tools
            .install("o/t", &"e".repeat(40), Some(1), &entries, b"d", &[])
            .unwrap();
        // SAFETY: neither call can fail.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        assert!(tools.writable_by(uid, &[gid]).unwrap().is_some());
        assert_eq!(
            tools.writable_by(uid.wrapping_add(1), &[u32::MAX]).unwrap(),
            None
        );
    }

    /// A user whose primary group cannot write the tools may belong to
    /// another that can.
    #[test]
    fn writable_by_counts_a_supplementary_group() {
        let scratch = temp("groups");
        let tools = Tools::new(&scratch);
        let entries = [entry("bin/x", "100755", "x")];
        tools
            .install("o/t", &"e".repeat(40), Some(1), &entries, b"d", &[])
            .unwrap();
        // Group-writable and not owner- or world-writable, but for the root
        // itself.
        for dir in [
            tools.root().to_path_buf(),
            tools.dir(&tools.current().unwrap().version),
        ] {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o575)).unwrap();
        }
        // The group a dir gets is its parent's on some systems, not the
        // process's: use the one the root has.
        // SAFETY: the call cannot fail.
        let uid = unsafe { libc::geteuid() };
        let gid = fs::metadata(tools.root()).unwrap().gid();
        let other = uid.wrapping_add(1);
        let found = tools.writable_by(other, &[u32::MAX, gid]).unwrap();
        assert!(found.is_some(), "a group the user is in can write");
        assert_eq!(tools.writable_by(other, &[u32::MAX]).unwrap(), None);
        // Restore, so the temp dir can be removed.
        for dir in [
            tools.root().to_path_buf(),
            tools.dir(&tools.current().unwrap().version),
        ] {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// A tools root that is a link, to a dir the user can write, is not
    /// passed over as a link.
    #[test]
    fn writable_by_resolves_a_root_that_is_a_link() {
        let real = temp("root-real");
        let scratch = temp("root-link");
        let link = scratch.join("tools");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let tools = Tools::new(&link);
        // SAFETY: neither call can fail.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        let found = tools.writable_by(uid, &[gid]).unwrap();
        assert_eq!(found, Some(fs::canonicalize(&real).unwrap()));
        // A link under the root to a dir the user can write is found too.
        let scratch = temp("root-inner");
        let tools = Tools::new(&scratch);
        let outside = temp("root-outside");
        std::os::unix::fs::symlink(&outside, tools.root().join("x")).unwrap();
        fs::set_permissions(tools.root(), fs::Permissions::from_mode(0o555)).unwrap();
        let found = tools.writable_by(uid, &[gid]).unwrap();
        fs::set_permissions(tools.root(), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            found,
            Some(fs::canonicalize(tools.root()).unwrap().join("x"))
        );
        // A root that is not there is an error, not a clean bill.
        let gone = Tools::new(&real.join("missing"));
        assert!(gone.writable_by(uid, &[gid]).is_err());
    }

    /// A tools root the user cannot write, in a dir it can, is replaceable
    /// whole: the user renames the root and puts its own there. So is a link
    /// to the root, and a dir above the link's target. The sticky bit makes
    /// a dir others write safe for an entry that is not theirs.
    #[test]
    fn writable_by_refuses_a_root_whose_parent_a_user_can_write() {
        let outer = temp("above");
        let tools = Tools::new(&outer.join("tools"));
        fs::create_dir_all(tools.root()).unwrap();
        // SAFETY: the call cannot fail.
        let uid = unsafe { libc::geteuid() };
        let other = uid.wrapping_add(1);
        let groups = [u32::MAX];
        let canon = |found: Option<PathBuf>| found.map(|dir| fs::canonicalize(dir).unwrap());
        let mode = |dir: &Path, bits: u32| {
            fs::set_permissions(dir, fs::Permissions::from_mode(bits)).unwrap();
        };
        mode(tools.root(), 0o755);
        mode(&outer, 0o755);
        assert_eq!(tools.writable_by(other, &groups).unwrap(), None);
        // Others can write the parent: they can rename the root.
        mode(&outer, 0o777);
        let found = canon(tools.writable_by(other, &groups).unwrap());
        assert_eq!(found, Some(fs::canonicalize(&outer).unwrap()));
        // Sticky: they cannot rename what is not theirs.
        mode(&outer, 0o1777);
        assert_eq!(tools.writable_by(other, &groups).unwrap(), None);
        // A group the user is in can write the parent.
        mode(&outer, 0o775);
        let outer_gid = fs::metadata(&outer).unwrap().gid();
        let found = canon(tools.writable_by(other, &[outer_gid]).unwrap());
        assert_eq!(found, Some(fs::canonicalize(&outer).unwrap()));
        // A root that is a link: the dir holding the link can replace it.
        mode(&outer, 0o755);
        let linked = temp("above-link");
        let link = linked.join("tools");
        std::os::unix::fs::symlink(tools.root(), &link).unwrap();
        mode(&linked, 0o777);
        let found = canon(Tools::new(&link).writable_by(other, &groups).unwrap());
        assert_eq!(found, Some(fs::canonicalize(&linked).unwrap()));
        mode(&linked, 0o755);
        mode(&outer, 0o755);
    }

    #[test]
    fn groups_of_includes_the_primary_group() {
        // SAFETY: neither call can fail.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        assert!(groups_of(uid, gid).contains(&gid));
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
