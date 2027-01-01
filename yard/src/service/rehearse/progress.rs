//! How long a rehearsal may go without moving. Its limit counts the time since
//! its processes last did something (one came or went, or used the processor),
//! not the clock, so a copy that is slow only because the host is busy is not
//! failed while it still moves. A longer ceiling on the clock still ends one
//! that moves for ever.
//!
//! Holds: the reading of a process tree, the fingerprint that says whether it
//! moved, and the two limits checked against it. Off Linux there is no `/proc`,
//! so a tree never moves and the stall limit applies from the start.
//!
//! Edit it for: what counts as moving, or how the ceiling is set. Both the
//! rehearsal's own start and the deploy that runs it check their tree with it.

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

    /// Read the tree under `root` if it is due, and say what it is over, if
    /// anything.
    pub(crate) fn over(&mut self, root: i32, now: Instant) -> Option<Over> {
        if self.looked.is_none_or(|at| now.duration_since(at) >= SCAN) {
            self.looked = Some(now);
            let tree = tree(root);
            if tree != self.seen {
                self.seen = tree;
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
/// has used, in pid order. Empty where `/proc` cannot be read.
fn tree(root: i32) -> Vec<(i32, u64)> {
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
            found.push((pid, ticks));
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
