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

    /// The last reading taken; empty before the first, or when nothing was
    /// there to read.
    pub(crate) fn last(&self) -> &[(i32, u64)] {
        &self.seen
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

/// The processes under `root`, root included, in pid order, each with a count
/// that grows as it uses the processor and as children of it end. A scan of a
/// busy host is slower than a short-lived child, and may miss every one; the
/// parent that waited for them still shows that they came and went.
///
/// When `own_main`, `root` is the watcher itself: its main thread is the one
/// doing the watching, so only its other threads count as its progress. Empty
/// where `/proc` cannot be read.
pub(crate) fn tree(root: i32, own_main: bool) -> Vec<(i32, u64)> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut children: HashMap<i32, Vec<(i32, u64)>> = HashMap::new();
    let mut found = Vec::new();
    for stat in entries.flatten().filter_map(|entry| {
        let text = std::fs::read_to_string(entry.path().join("stat")).ok()?;
        parse(&text)
    }) {
        let count = stat.ticks + stat.reaped;
        if stat.pid == root {
            match own_main {
                true => found.extend(other_threads(root)),
                false => found.push((root, count)),
            }
        }
        children
            .entry(stat.parent)
            .or_default()
            .push((stat.pid, count));
    }
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        for &(pid, count) in children.get(&parent).into_iter().flatten() {
            parents.push(pid);
            found.push((pid, count));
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
            Some((tid, parse(&text)?.ticks))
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
        .map(|stat| vec![(stat.pid, stat.ticks)])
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

/// What is read of a `stat` line.
struct Stat {
    pid: i32,
    parent: i32,
    /// The processor ticks used, user plus system.
    ticks: u64,
    /// The page faults of the children it has waited for (`cminflt`). Every
    /// process that ran has some, where its ticks are often 0. The kernel gives
    /// each thread its whole process's count, so it says nothing of one thread.
    reaped: u64,
}

fn parse(text: &str) -> Option<Stat> {
    let (head, rest) = text.rsplit_once(')')?;
    let pid = head.split_once(' ')?.0.parse().ok()?;
    // The fields after the name, counted from the state (field 3 of the line).
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let parent = fields.get(1)?.parse().ok()?;
    let user: u64 = fields.get(11)?.parse().ok()?;
    let system: u64 = fields.get(12)?.parse().ok()?;
    Some(Stat {
        pid,
        parent,
        ticks: user + system,
        reaped: fields.get(8)?.parse().ok()?,
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    use super::tree;

    #[test]
    fn a_child_that_came_and_went_between_two_readings_is_progress() {
        let mut shell = crate::testing::command("sh")
            .args(["-c", "echo up; read go; sleep 0; echo done; read end"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let root = shell.id() as i32;
        let mut said = BufReader::new(shell.stdout.take().unwrap()).lines();
        assert_eq!(said.next().unwrap().unwrap(), "up");
        let before = tree(root, false);
        shell.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
        assert_eq!(said.next().unwrap().unwrap(), "done");
        let after = tree(root, false);
        shell.kill().unwrap();
        shell.wait().unwrap();
        // Neither reading saw the child.
        assert_eq!((before.len(), after.len()), (1, 1));
        assert_ne!(before, after);
    }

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
