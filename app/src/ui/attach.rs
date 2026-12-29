//! Files attached to a draft (app.md, ticket 21; Amendment D-320-1): the reply box's and the
//! new-thread box's. They belong to the draft: each is copied onto the device when attached and
//! kept with the text through leaving the box and a restart, and is uploaded only on Send. Each
//! chip shows its upload's progress; a failed upload keeps the post unsent and its chip offers
//! the error and Retry.
//!
//! The copies are kept in `attached/` beside the settings, with the draft. Where a drop goes is
//! here too. An image's chip is its thumbnail (`thumb`); any other file's is its name.

pub(crate) mod thumb;

use super::icons::{CLOSE, PLUS, RETRY, glyph};
use crate::ui::Fit as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rune::{AppHandle, ClipboardContent, El, Tx, col, row, text};
use rune_kit::Kit;
use serde::{Deserialize, Serialize};

use super::{State, channel, thread};
use crate::client::Fetch;
use crate::client::files::{self, MOST};
use crate::client::picture::WriteError;
use crate::platform::{self, From, PickedFiles};

/// The box files go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// The reply box of thread `id`.
    Reply(u64),
    /// A ticket page's comment box, before or after its thread exists.
    Ticket(u64),
    /// The open channel's new-thread box.
    NewThread,
}

/// The notice a drop with no box to take it shows, for [`NOTICE_SECS`].
pub(crate) const NO_BOX: &str = "Open a thread or a channel to attach files.";
pub(crate) const NOTICE_SECS: f64 = 4.0;

/// Where an upload stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Up {
    #[default]
    Waiting,
    /// This many bytes have gone.
    Going(u64),
    /// The line the owner reads.
    Failed(String),
}

/// A file attached to a draft.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Attached {
    pub(crate) name: String,
    pub(crate) size: u64,
    /// The owner gave it no name: `name` is the app's, as for a pasted image.
    #[serde(default)]
    unnamed: bool,
    /// The name of its copy in the folder of attached files.
    kept: String,
    /// What Yard named it once uploaded: a retry does not upload it again while the id is fresh.
    #[serde(default)]
    pub(crate) id: Option<u64>,
    /// When `id` was given, in milliseconds since 1970 UTC.
    #[serde(default)]
    at: i64,
    /// Its bytes, until the draft is next restored: with no folder (a test, a `--snap` run)
    /// they are kept only here.
    #[serde(skip)]
    bytes: Option<Arc<Vec<u8>>>,
    #[serde(skip)]
    pub(crate) up: Arc<Mutex<Up>>,
}

/// How long an id Yard gave is reused. Yard drops an upload that no post has taken after an
/// hour, so a file whose id is older than this is uploaded again from its copy on the device.
const FRESH_MS: i64 = 30 * 60 * 1000;

impl Attached {
    /// Tests only: a file of three bytes held in memory.
    #[cfg(test)]
    pub(crate) fn held(name: &str) -> Self {
        Self {
            name: name.into(),
            size: 3,
            unnamed: false,
            kept: name.into(),
            id: None,
            at: 0,
            bytes: Some(Arc::new(b"abc".to_vec())),
            up: Arc::default(),
        }
    }

    /// Whether its id, if it has one, is still one Yard holds, `now` being the time of the send.
    fn fresh(&self, now: i64) -> Option<u64> {
        self.id.filter(|_| (0..FRESH_MS).contains(&(now - self.at)))
    }

    pub(crate) fn up(&self) -> Up {
        self.up.lock().map(|u| u.clone()).unwrap_or_default()
    }

    fn set(&self, up: Up) {
        if let Ok(mut u) = self.up.lock() {
            *u = up;
        }
    }

    /// Its bytes: those held, else its copy on the device.
    fn bytes(&self, dir: Option<&Path>) -> Result<Arc<Vec<u8>>, String> {
        if let Some(b) = &self.bytes {
            return Ok(Arc::clone(b));
        }
        dir.and_then(|d| std::fs::read(d.join(&self.kept)).ok())
            .map(Arc::new)
            .ok_or_else(|| format!("{} is no longer on this device", self.name))
    }
}

/// Where attached files are copied: a folder beside the settings file. `None` when the settings
/// are kept nowhere.
pub(crate) fn dir(settings: Option<&Path>) -> Option<PathBuf> {
    Some(settings?.parent()?.join("attached"))
}

/// A name for a copy no other has.
fn unique() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!("{}-{}", stamp(), N.fetch_add(1, Ordering::Relaxed))
}

/// Now, as fine as the clock gives it: the counter starts at 0 in every process, so this alone
/// keeps apart the names two copies of the app make.
#[cfg(not(target_arch = "wasm32"))]
fn stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

/// Now. `SystemTime::now` panics in a browser.
#[cfg(target_arch = "wasm32")]
fn stamp() -> u128 {
    crate::profile::now_ms() as u128
}

/// Where the files of the draft kept under `draft` are kept.
pub(crate) fn key(draft: &str) -> String {
    format!("files:{draft}")
}

/// The files of `to`, and the settings key they are kept under.
fn slot(st: &mut State, to: Target) -> Option<(String, &mut Vec<Attached>)> {
    match to {
        Target::Reply(id) => thread::files(st, id),
        Target::Ticket(_) => None,
        Target::NewThread => channel::files(st),
    }
}

/// Whether `to` is sending: its files are fixed until the send ends.
fn busy(st: &mut State, to: Target) -> bool {
    match to {
        Target::Reply(id) => thread::busy(st, id),
        Target::Ticket(at) => super::ticket::comments::busy(st, at),
        Target::NewThread => channel::busy(st),
    }
}

/// Keeps the list of `to`'s files with the app's settings.
fn keep(st: &mut State, to: Target) {
    let Some((key, list)) = slot(st, to) else {
        return;
    };
    let list = list.clone();
    if list.is_empty() {
        st.unset(&key);
    } else {
        st.put(&key, &list);
    }
}

/// The files kept under `draft`.
pub(crate) fn restored(st: &State, draft: &str) -> Vec<Attached> {
    crate::prefs::get(&st.prefs, &key(draft)).unwrap_or_default()
}

/// Shows `line` over the window for [`NOTICE_SECS`].
pub(crate) fn notice(st: &mut State, line: impl Into<String>, tx: &mut Tx) {
    let until = st.clock + NOTICE_SECS;
    st.notice = Some((line.into(), until));
    tx.wake_at(until);
}

/// Whether `to`'s box holds an edit, which changes text only and takes no files.
fn editing(st: &mut State, to: Target) -> bool {
    matches!(to, Target::Reply(id) if thread::edit::active(st, id))
}

/// Attaches `picked` to `to`, as many as the limit leaves room for, each copied onto the device.
pub(crate) fn add(st: &mut State, to: Target, picked: Vec<(String, Vec<u8>)>, tx: &mut Tx) {
    attach(st, to, picked, 0, tx);
}

/// [`add`], the first `unnamed` of `picked` having no name of the owner's.
fn attach(st: &mut State, to: Target, picked: Vec<(String, Vec<u8>)>, unnamed: usize, tx: &mut Tx) {
    if picked.is_empty() || busy(st, to) || editing(st, to) {
        return;
    }
    let folder = st.attached.clone();
    let Some((_, list)) = slot(st, to) else {
        return;
    };
    let room = MOST.saturating_sub(list.len());
    let over = picked.len() > room;
    let mut lost = Vec::new();
    for (at, (name, bytes)) in picked.into_iter().take(room).enumerate() {
        let kept = unique();
        if let Some(d) = &folder
            && std::fs::create_dir_all(d)
                .and_then(|()| std::fs::write(d.join(&kept), &bytes))
                .is_err()
        {
            // With no copy on the device the draft would lose it at a restart: it is not attached.
            let _ = std::fs::remove_file(d.join(&kept));
            lost.push(name);
            continue;
        }
        list.push(Attached {
            name,
            size: bytes.len() as u64,
            unnamed: at < unnamed,
            kept,
            id: None,
            at: 0,
            bytes: Some(Arc::new(bytes)),
            up: Arc::default(),
        });
    }
    keep(st, to);
    if !lost.is_empty() {
        notice(
            st,
            format!("Could not keep {} on this device.", lost.join(", ")),
            tx,
        );
    } else if over {
        notice(st, format!("At most {MOST} files go on a post."), tx);
    }
}

/// What a picker gave: attached, or why not shown as a notice.
fn picked(st: &mut State, to: Target, answer: PickedFiles, tx: &mut Tx) {
    match answer {
        Ok(files) => add(st, to, files, tx),
        Err(why) => notice(st, why, tx),
    }
}

/// Opens a picker for files to attach to `to`.
pub(crate) fn pick(st: &mut State, to: Target, from: From, tx: &mut Tx) {
    let room = match slot(st, to) {
        Some((_, list)) => MOST.saturating_sub(list.len()),
        None => return,
    };
    if room == 0 {
        return notice(st, format!("At most {MOST} files go on a post."), tx);
    }
    platform::pick_files(tx, from, room, move |st: &mut State, answer, tx| {
        picked(st, to, answer, tx)
    });
}

/// Drops the file kept as `kept` from `to`, and its copy.
pub(crate) fn remove(st: &mut State, to: Target, kept: &str) {
    if busy(st, to) {
        return;
    }
    let folder = st.attached.clone();
    let Some((_, list)) = slot(st, to) else {
        return;
    };
    list.retain(|a| a.kept != kept);
    if let Some(d) = folder {
        let _ = std::fs::remove_file(d.join(kept));
    }
    keep(st, to);
}

/// What was pasted into `to`'s box: an image is attached as `pasted-<n>.png`, copied files as
/// themselves. Returns whether the paste was taken; plain text is left to the box.
pub(crate) fn paste(st: &mut State, to: Target, content: &ClipboardContent, tx: &mut Tx) -> bool {
    if editing(st, to) {
        return content.image().is_some() || !content.files().is_empty();
    }
    let mut got = Vec::new();
    if let Some(image) = content.image() {
        let n = match pasted_so_far(st, to) {
            Some(n) => n,
            None => return false,
        };
        got.push((format!("pasted-{}.png", n + 1), image.png().to_vec()));
    }
    let unnamed = got.len();
    if !content.files().is_empty() {
        // One past the limit, so that `add` says the rest were left off.
        match platform::read_all(content.files(), MOST + 1) {
            Ok(files) => got.extend(files),
            Err(why) => notice(st, why, tx),
        }
    }
    if got.is_empty() {
        return content.image().is_some() || !content.files().is_empty();
    }
    attach(st, to, got, unnamed, tx);
    true
}

/// The highest `n` among the `pasted-<n>.png` files of `to`, or `None` with no box.
fn pasted_so_far(st: &mut State, to: Target) -> Option<u32> {
    let (_, list) = slot(st, to)?;
    Some(
        list.iter()
            .filter_map(|a| pasted(&a.name))
            .max()
            .unwrap_or(0),
    )
}

/// `n` of a name `pasted-<n>.png`.
fn pasted(name: &str) -> Option<u32> {
    name.strip_prefix("pasted-")?
        .strip_suffix(".png")?
        .parse()
        .ok()
}

/// Files dropped on the window: to `to`, or with no box on screen to take them, nothing
/// attached and the notice.
pub(crate) fn dropped(st: &mut State, to: Option<Target>, paths: &[PathBuf], tx: &mut Tx) {
    let Some(to) = to else {
        return notice(st, NO_BOX, tx);
    };
    if editing(st, to) {
        return;
    }
    let room = match slot(st, to) {
        Some((_, list)) => MOST.saturating_sub(list.len()),
        None => return notice(st, NO_BOX, tx),
    };
    match platform::read_all(paths, room.max(1)) {
        Ok(files) => {
            let over = paths.len() > room;
            add(st, to, files, tx);
            if over && room == 0 {
                notice(st, format!("At most {MOST} files go on a post."), tx);
            }
        }
        Err(why) => notice(st, why, tx),
    }
}

/// What the uploads of a send gave: Yard's id for each file that went, by its copy's name, and
/// the first that failed.
pub(crate) struct Uploads {
    /// The time of the send, which stamps the ids that are new.
    pub(crate) at: i64,
    pub(crate) ids: Vec<(String, u64)>,
    pub(crate) failed: Option<(String, WriteError)>,
}

impl Uploads {
    pub(crate) fn all(&self) -> Vec<u64> {
        self.ids.iter().map(|(_, id)| *id).collect()
    }
}

/// Uploads each of `files` not yet uploaded, or uploaded before [`FRESH_MS`] ago at `now`, in
/// order, stopping at the first that fails. Each one's progress goes to its chip, and `wake`
/// draws it.
pub(crate) fn upload(
    fetch: &dyn Fetch,
    origin: &str,
    dir: Option<&Path>,
    files: &[Attached],
    now: i64,
    wake: &(dyn Fn() + Sync),
) -> Uploads {
    let mut out = Uploads {
        at: now,
        ids: Vec::new(),
        failed: None,
    };
    for a in files {
        if let Some(id) = a.fresh(now) {
            out.ids.push((a.kept.clone(), id));
            continue;
        }
        a.set(Up::Going(0));
        wake();
        let sent = match a.bytes(dir) {
            Ok(bytes) => {
                let shown = AtomicU64::new(0);
                let size = bytes.len().max(1) as u64;
                files::upload(fetch, origin, &a.name, a.unnamed, &bytes, &|n| {
                    a.set(Up::Going(n));
                    // A redraw for each hundredth that goes, not each chunk.
                    let pct = n * 100 / size;
                    if shown.swap(pct, Ordering::Relaxed) != pct {
                        wake();
                    }
                })
            }
            Err(why) => Err(WriteError::Refused(why)),
        };
        match sent {
            Ok(id) => {
                a.set(Up::Waiting);
                out.ids.push((a.kept.clone(), id));
            }
            Err(e) => {
                a.set(Up::Failed(e.line()));
                out.failed = Some((a.kept.clone(), e));
                break;
            }
        }
    }
    wake();
    out
}

/// A closure that draws the app again, from any thread.
pub(crate) fn waker(handle: Option<AppHandle<State>>) -> impl Fn() + Sync + Send + 'static {
    let handle = Mutex::new(handle);
    move || {
        if let Some(h) = handle.lock().ok().and_then(|h| h.clone()) {
            h.update(|_, _| {});
        }
    }
}

/// Records the ids `got` gave the files of `to`.
pub(crate) fn uploaded(st: &mut State, to: Target, got: &Uploads) {
    if let Some((_, list)) = slot(st, to) {
        list.iter_mut().for_each(|a| record(a, got));
    }
    keep(st, to);
}

/// Notes the id `got` gave `a`, stamped with the send's time when it is a new one.
fn record(a: &mut Attached, got: &Uploads) {
    if let Some((_, id)) = got.ids.iter().find(|(k, _)| *k == a.kept)
        && a.fresh(got.at) != Some(*id)
    {
        a.id = Some(*id);
        a.at = got.at;
    }
}

/// The console refused the post: the ids may be what it refused (used or unknown), so each file
/// is uploaded again on the next send.
pub(crate) fn forget_ids(st: &mut State, to: Target) {
    if let Some((_, list)) = slot(st, to) {
        for a in list.iter_mut() {
            a.id = None;
        }
    }
    keep(st, to);
}

/// [`forget_ids`] for the draft kept under `draft` when its box is not open.
pub(crate) fn forget_ids_closed(st: &mut State, draft: &str) {
    edit_closed(st, draft, |list, _| {
        for a in list.iter_mut() {
            a.id = None;
        }
    });
}

/// The post carrying the files with `ids` was written: they leave the draft, and their copies
/// the device.
pub(crate) fn sent(st: &mut State, to: Target, ids: &[u64]) {
    let folder = st.attached.clone();
    let Some((_, list)) = slot(st, to) else {
        return;
    };
    list.retain(|a| {
        let gone = a.id.is_some_and(|id| ids.contains(&id));
        if gone && let Some(d) = &folder {
            let _ = std::fs::remove_file(d.join(&a.kept));
        }
        !gone
    });
    keep(st, to);
}

/// Changes the files kept under the settings key `draft`, whose box is not open.
fn edit_closed(st: &mut State, draft: &str, f: impl FnOnce(&mut Vec<Attached>, Option<&Path>)) {
    let key = key(draft);
    let mut list: Vec<Attached> = crate::prefs::get(&st.prefs, &key).unwrap_or_default();
    f(&mut list, st.attached.as_deref());
    if list.is_empty() {
        st.unset(&key);
    } else {
        st.put(&key, &list);
    }
}

/// [`uploaded`] for the draft kept under `draft` when its box is not open.
pub(crate) fn uploaded_closed(st: &mut State, draft: &str, got: &Uploads) {
    edit_closed(st, draft, |list, _| {
        list.iter_mut().for_each(|a| record(a, got))
    });
}

/// [`sent`] for the draft kept under `draft` when its box is not open.
pub(crate) fn sent_closed(st: &mut State, draft: &str, ids: &[u64]) {
    edit_closed(st, draft, |list, folder| {
        list.retain(|a| {
            let gone = a.id.is_some_and(|id| ids.contains(&id));
            if gone && let Some(d) = folder {
                let _ = std::fs::remove_file(d.join(&a.kept));
            }
            !gone
        });
    });
}

/// "512 B", "3.6 KB", "1.2 MB".
pub(crate) fn size(n: u64) -> String {
    match n {
        0..1000 => format!("{n} B"),
        1000..1_000_000 => format!("{:.1} KB", n as f64 / 1000.0),
        _ => format!("{:.1} MB", n as f64 / 1_000_000.0),
    }
}

/// The chips of the files attached to `to`: each its name and its size, or an image's thumbnail;
/// its upload's progress, or the error with Retry; and a button that takes it off.
pub(crate) fn chips(list: &[Attached], to: Target, sending: bool, k: &Kit) -> Option<El> {
    if list.is_empty() {
        return None;
    }
    let mut out = row()
        .key("attached")
        .w_full()
        .flex_wrap()
        .items_end()
        .gap(6.0);
    for (i, a) in list.iter().enumerate() {
        let up = a.up();
        let pixels = match thumb::of(a) {
            thumb::Thumb::Not => None,
            thumb::Thumb::Reading => Some(None),
            thumb::Thumb::Ready(p) => Some(Some(p)),
        };
        if let Some(pixels) = pixels {
            let (status, failed) = match &up {
                Up::Failed(why) => (Some(why.clone()), true),
                Up::Going(n) if sending => (
                    Some(format!("Uploading {}%", n * 100 / a.size.max(1))),
                    false,
                ),
                _ if a.id.is_some() && sending => (Some("Uploaded".into()), false),
                _ => (None, false),
            };
            out = out.child(thumb::chip(
                a,
                i,
                to,
                pixels.as_ref(),
                status,
                failed,
                sending,
                k,
            ));
            continue;
        }
        let (status, failed) = match &up {
            Up::Failed(why) => (why.clone(), true),
            Up::Going(n) if sending => {
                let pct = n * 100 / a.size.max(1);
                (format!("Uploading {pct}%"), false)
            }
            _ if a.id.is_some() && sending => ("Uploaded".into(), false),
            _ => (size(a.size), false),
        };
        let mut chip = row()
            .key(format!("chip-{i}"))
            .gap(6.0)
            .center_y()
            .pl(10.0)
            .pr(4.0)
            .py(4.0)
            .radius(8.0)
            .max_w(320.0)
            .fill(k.c.bg_deep)
            .border(
                1.0,
                if failed {
                    k.c.danger.fg
                } else {
                    k.c.border_muted
                },
            )
            .child(
                col()
                    .min_w(0.0)
                    .shrink()
                    .child(
                        text(a.name.clone())
                            .font(k.ty.small_medium)
                            .color(k.c.text_base)
                            .fit(k)
                            .key(format!("chip-name-{i}")),
                    )
                    .child(
                        text(status)
                            .font(k.ty.small)
                            .color(if failed {
                                k.c.danger.fg
                            } else {
                                k.c.text_muted
                            })
                            .fit(k)
                            .key(format!("chip-status-{i}")),
                    ),
            );
        if failed && !sending {
            chip = chip.child(
                glyph(&RETRY, "Retry")
                    .on_press(move |st: &mut State| send(st, to))
                    .build(k)
                    .key(format!("chip-retry-{i}")),
            );
        }
        if !sending {
            let kept = a.kept.clone();
            chip = chip.child(
                glyph(&CLOSE, format!("Remove {}", a.name))
                    .on_press(move |st: &mut State| remove(st, to, &kept))
                    .build(k)
                    .key(format!("chip-remove-{i}")),
            );
        }
        out = out.child(chip);
    }
    Some(out)
}

pub(super) fn send(st: &mut State, to: Target) {
    match to {
        Target::Reply(id) => thread::send(st, id),
        Target::Ticket(at) => super::ticket::comments::send(st, at),
        Target::NewThread => channel::send(st),
    }
}

/// The Mac's button that attaches. iPhone's box has + and its menu instead (`phone_box`).
pub(crate) fn button(to: Target, sending: bool, k: &Kit) -> El {
    let button = glyph(&PLUS, "Attach")
        .disabled(sending)
        .on_press(move |st: &mut State, tx: &mut Tx| pick(st, to, From::Files, tx))
        .build(k)
        .key("attach");
    row().gap(4.0).center_y().child(button)
}

/// The notice over the window, while it lasts.
pub(crate) fn notice_view(st: &State, k: &Kit) -> Option<El> {
    let (line, _) = st.notice.as_ref()?;
    Some(
        row()
            .pin(Some(0.0), None, Some(0.0), Some(24.0))
            .child(rune::el().grow(1.0))
            .child(
                text(line.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .px(14.0)
                    .py(10.0)
                    .radius(10.0)
                    .fill(k.c.bg_deep)
                    .border(1.0, k.c.border_muted)
                    .role("status")
                    .key("notice"),
            )
            .child(rune::el().grow(1.0)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copys_name_is_stamped_in_nanoseconds() {
        let name = unique();
        let stamp: u128 = name.split('-').next().unwrap().parse().unwrap();
        // Nanoseconds since 1970 passed 10^18 in 2001; milliseconds are near 10^12.
        assert!(stamp > 1_000_000_000_000_000_000, "{name}");
    }

    #[test]
    fn a_size_reads_in_bytes_kilobytes_or_megabytes() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(3710), "3.7 KB");
        assert_eq!(size(2_400_000), "2.4 MB");
    }

    #[test]
    fn a_pasted_name_gives_its_number() {
        assert_eq!(pasted("pasted-3.png"), Some(3));
        assert_eq!(pasted("pasted-x.png"), None);
        assert_eq!(pasted("plan.png"), None);
    }

    fn held(name: &str, id: Option<u64>, at: i64) -> Attached {
        Attached {
            name: name.into(),
            size: 3,
            unnamed: false,
            kept: name.into(),
            id,
            at,
            bytes: Some(Arc::new(b"abc".to_vec())),
            up: Arc::default(),
        }
    }

    #[test]
    fn an_id_older_than_half_an_hour_is_uploaded_again_and_a_fresh_one_is_used_as_it_is() {
        let fake = crate::fixtures::Fake::console();
        let now = 5 * FRESH_MS;
        let mut files = [
            held("stale", Some(7), now - FRESH_MS - 1),
            held("fresh", Some(8), now - 1000),
            // An id kept before ids carried their time: it cannot be told to be fresh.
            held("unstamped", Some(9), 0),
            held("new", None, 0),
        ];
        let got = upload(&fake, "https://yard.example", None, &files, now, &|| {});
        assert!(got.failed.is_none());
        assert_eq!(
            got.ids,
            [
                ("stale".into(), 101),
                ("fresh".into(), 8),
                ("unstamped".into(), 102),
                ("new".into(), 103)
            ]
        );
        let names: Vec<_> = fake.uploads().into_iter().map(|u| u.1).collect();
        assert_eq!(names, ["stale", "unstamped", "new"]);
        // Each has a name of the owner's, so the upload says nothing of that.
        let urls = fake.uploads().into_iter().map(|u| u.0);
        assert!(urls.into_iter().all(|u| u.ends_with("/api/files")));
        files.iter_mut().for_each(|a| record(a, &got));
        // A reused id keeps the time it was given; a new one takes the send's.
        assert_eq!((files[1].id, files[1].at), (Some(8), now - 1000));
        assert_eq!((files[0].id, files[0].at), (Some(101), now));
    }

    /// `--data-dir`, through the path `main` takes it (the flags give the prefs, the app starts
    /// on them): a settings write, a picture and an attached file land under the directory, no
    /// path the state holds is in the default directory, and no credential is kept.
    #[test]
    fn a_data_dir_copy_writes_only_under_its_directory() {
        use crate::ui::{APP_ID, home};
        use crate::ui_tests::{KEPT, PHONE, device_for, home_settled, runtime_args, until};
        use rune::prefs::Prefs;

        let dir = std::env::temp_dir().join(format!("yard-app-data-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The seed step 4 copies in: the console's address.
        Prefs::at(dir.join("prefs.json"))
            .set("origin", KEPT)
            .unwrap();
        let default = Prefs::open(APP_ID)
            .path()
            .and_then(|p| p.parent().map(Path::to_path_buf));

        let fake = Arc::new(crate::fixtures::Fake::console());
        let arg = dir.to_str().unwrap();
        let mut rt = runtime_args(&fake, &["--data-dir", arg], device_for(PHONE), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, tx| {
            channel::open(
                st,
                channel::Place::Channel(crate::client::topics::Channel::General, "General".into()),
            );
            add(
                st,
                Target::NewThread,
                vec![("a.txt".into(), b"hi".to_vec())],
                tx,
            );
            let hash = crate::pictures::sha256_hex(b"png");
            crate::pictures::keep(st.pictures.as_ref().unwrap(), &hash, b"png");
        });
        let (held, kept) = {
            let mut out = None;
            rt.update(|st, _| {
                out = Some((
                    [
                        st.prefs.path().map(Path::to_path_buf),
                        st.pictures.clone(),
                        st.attached.clone(),
                    ],
                    st.keep_session,
                ))
            });
            out.unwrap()
        };
        assert!(!kept, "a --data-dir copy keeps no session");
        for path in held {
            let path = path.expect("every file the app writes has a place");
            assert!(path.starts_with(&dir), "{path:?} is outside {dir:?}");
            assert!(default.as_ref().is_none_or(|d| !path.starts_with(d)));
        }
        let files = |sub: &str| std::fs::read_dir(dir.join(sub)).unwrap().count();
        assert_eq!((files("attached"), files("pictures")), (1, 1));
        let prefs = std::fs::read_to_string(dir.join("prefs.json")).unwrap();
        assert!(
            prefs.contains("a.txt"),
            "the draft's file is in the prefs: {prefs}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
