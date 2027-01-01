//! How long a rehearsal may go without moving. Its limit counts the time since
//! its processes last did something (one came or went, or used the processor),
//! not the clock, so a copy that is slow only because the host is busy is not
//! failed while it still moves. A longer ceiling on the clock still ends one
//! that moves for ever.
//!
//! Holds: the reading of a process tree or of one thread, the fingerprint that
//! says whether it moved, and the two limits checked against it. Off Linux
//! there is no `/proc`, so nothing moves and the stall limit applies from the
//! start.
//!
//! Edit it for: what counts as moving, or how the ceiling is set. The deploy
//! that runs a rehearsal watches its tree, the rehearsal watches its start's
//! tree, and the rehearsal watches its own preparing and clean-up threads.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How many times the stall limit the clock allows a tree in all.
pub(crate) const CEILING_FACTOR: u32 = 4;

/// How often a tree is read. Reading `/proc` is not free on a busy host.
const SCAN: Duration = Duration::from_millis(250);

/// What a tree is over, when it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Over {
    /// Nothing in it moved for the stall limit.
    Stalled,
    /// It ran for the ceiling, however it moved.
    TooLong,
}

/// A process tree being watched, and when it last moved.
pub(crate) struct Patience {
    stall: Duration,
    ceiling: Duration,
    began: Instant,
    looked: Option<Instant>,
    moved: Instant,
    seen: Vec<(i32, u64)>,
}

impl Patience {
    /// Watch a tree from `now`: it is over `stall` after its last move, and
    /// [`CEILING_FACTOR`] times `stall` after `now` in all.
    pub(crate) fn new(stall: Duration, now: Instant) -> Patience {
        Patience {
            stall,
            ceiling: stall * CEILING_FACTOR,
            began: now,
            looked: None,
            moved: now,
            seen: Vec::new(),
        }
    }

    /// The same watch, with `ceiling` in place of [`CEILING_FACTOR`] times the
    /// stall limit. The stall rule is unchanged.
    pub(crate) fn with_ceiling(mut self, ceiling: Duration) -> Patience {
        self.ceiling = ceiling;
        self
    }

    /// Read what is watched, with `read`, if it is due, and say what it is over,
    /// if anything.
    pub(crate) fn over(
        &mut self,
        now: Instant,
        read: impl FnOnce() -> Vec<(i32, u64)>,
    ) -> Option<Over> {
        if self.looked.is_none_or(|at| now.duration_since(at) >= SCAN) {
            self.looked = Some(now);
            let seen = read();
            if seen != self.seen {
                self.seen = seen;
                self.moved = now;
            }
        }
        if now.duration_since(self.moved) >= self.stall {
            Some(Over::Stalled)
        } else if now.duration_since(self.began) >= self.ceiling {
            Some(Over::TooLong)
        } else {
            None
        }
    }
}

/// The processes under `root`, root included, each with the processor ticks it
/// has used, in pid order. When `own_main`, `root` is the watcher itself: its
/// main thread is the one doing the watching, so only its other threads count
/// as its progress. Empty where `/proc` cannot be read.
pub(crate) fn tree(root: i32, own_main: bool) -> Vec<(i32, u64)> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut children: HashMap<i32, Vec<(i32, u64)>> = HashMap::new();
    let mut found = Vec::new();
    for (pid, parent, ticks) in entries.flatten().filter_map(|entry| {
        let text = std::fs::read_to_string(entry.path().join("stat")).ok()?;
        parse(&text)
    }) {
        if pid == root {
            match own_main {
                true => found.extend(other_threads(root)),
                false => found.push((pid, ticks)),
            }
        }
        children.entry(parent).or_default().push((pid, ticks));
    }
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        for &(pid, ticks) in children.get(&parent).into_iter().flatten() {
            parents.push(pid);
            found.push((pid, ticks));
        }
    }
    found.sort_unstable();
    found
}

/// The threads of `pid` but its main one, with the ticks each has used.
fn other_threads(pid: i32) -> Vec<(i32, u64)> {
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let tid: i32 = entry.file_name().to_str()?.parse().ok()?;
            if tid == pid {
                return None;
            }
            let text = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            let (_, _, ticks) = parse(&text)?;
            Some((tid, ticks))
        })
        .collect()
}

/// The processor ticks of thread `tid` of `pid`, as a tree of one. Empty while
/// `tid` is not yet known (0), and once the thread has ended.
pub(crate) fn thread(pid: i32, tid: i32) -> Vec<(i32, u64)> {
    if tid == 0 {
        return Vec::new();
    }
    let text = std::fs::read_to_string(format!("/proc/{pid}/task/{tid}/stat")).ok();
    text.and_then(|text| parse(&text))
        .map(|(tid, _, ticks)| vec![(tid, ticks)])
        .unwrap_or_default()
}

/// The kernel's id of the calling thread, for [`thread`]. 0 where there is no
/// such id to read.
#[cfg(target_os = "linux")]
pub(crate) fn this_thread() -> i32 {
    // SAFETY: gettid takes no arguments and has no memory effects.
    unsafe { libc::syscall(libc::SYS_gettid) as i32 }
}

/// The kernel's id of the calling thread, for [`thread`]. 0 where there is no
/// such id to read.
#[cfg(not(target_os = "linux"))]
pub(crate) fn this_thread() -> i32 {
    0
}

/// The pid, the parent and the processor ticks (user plus system) of a `stat`
/// line.
fn parse(text: &str) -> Option<(i32, i32, u64)> {
    let (head, rest) = text.rsplit_once(')')?;
    let pid = head.split_once(' ')?.0.parse().ok()?;
    // The fields after the name, counted from the state (field 3 of the line).
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let parent = fields.get(1)?.parse().ok()?;
    let user: u64 = fields.get(11)?.parse().ok()?;
    let system: u64 = fields.get(12)?.parse().ok()?;
    Some((pid, parent, user + system))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::tree;

    #[test]
    fn a_watchers_own_main_thread_is_left_out_of_what_counts_as_progress() {
        let mut child = crate::testing::command("sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        let counted = tree(pid, false);
        let left_out = tree(pid, true);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(counted.iter().any(|&(seen, _)| seen == pid));
        assert!(left_out.iter().all(|&(seen, _)| seen != pid));
    }
}
