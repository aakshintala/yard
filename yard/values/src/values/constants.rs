//! Shared protocol and resource limits; their former owners re-export them.

/// Follows the harness's no-more-turn marker when a changed pick holds a
/// message for the following run; the sender removes it before delivery.
pub const REPICKED: char = '\u{1f}';

/// `yardd` holds less than this of its own an hour after it starts.
pub const NOW_LIMIT_MB: u64 = 150;

/// `yardd`'s peak since it started stays under this.
pub const PEAK_LIMIT_MB: u64 = 300;

/// About the most memory one dispatcher pass holds in decoded ticket
/// histories so as not to load them again. Dropped when the pass ends.
pub const PASS_HISTORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;

/// The percent of one core `yardd` is held to. On 2026-12-24 `yardd` used 58%
/// to 92% of one core per 10 minutes on the box, from 19:20Z to 20:40Z, with
/// the fault t-1748 is to fix, whose target is a small share of a core: an
/// alert before that fix is correct. The yard role revisits the number after
/// it.
pub const CPU_LIMIT_PERCENT: u64 = 50;

/// The facts pack's budget. Every line is cut to a few hundred bytes, and a
/// pack past this leaves lines out in `status_notes/trim.rs`'s order.
pub const PACK_MAX_BYTES: usize = 24_000;

/// The lanes disk's floor when no `[[disks]]` entry names it, in GB.
pub const LANES_DISK_MIN_FREE_GB: u64 = 20;

/// A run of a ticket is kept at least this long after the ticket closes.
pub const KEEP_AFTER_CLOSE_DAYS: u64 = 30;

/// The default `split_lines`.
pub const DEFAULT_SPLIT_LINES: u32 = 800;

/// `[console] workflow_diff_max_lines` when none is given.
pub const DEFAULT_WORKFLOW_DIFF_MAX_LINES: usize = 200;

/// How a job stopped at the end of its host's lease ended.
pub const LOST: &str = "lost";

/// Event names that stop a ticket until one of [`RELEASES`] follows.
pub const STOPS: [&str; 2] = ["parked", SPEND_STOPPED];

/// Event names that release a stop: an unpark, or a close request, which
/// must run.
pub const RELEASES: [&str; 2] = [UNPARKED, "close.requested"];

/// Appended by `yardd`, not the conductor, when the spend brake stopped the
/// ticket, at launch or before one of its jobs starts. `measure` is always
/// `cost`. `cost_usd` is the ticket's cost and `median_cost_usd` the upper
/// median cost of the merged tickets it was compared with: `median_of` is
/// `tier` when those are the repo's merged tickets of the ticket's effective
/// tier (named in `median_tier`), and `all` when they are all the repo's merged
/// tickets (`median_tier` null); `median_sample` is how many there were. Both
/// sides are counted the same way: each model job's recorded cost, estimated by
/// the runner or not, and a started job with no cost (the job about to start,
/// with no handle yet, is not counted) at the upper median cost of the repo's
/// jobs of its step and the tier recorded on its row, else of its step across
/// tiers, else $0. `estimated_jobs` counts the ticket's jobs counted at a
/// median and `jobs_at_zero` those counted at $0. A cost of zero is a cost, so
/// a median of $0 stops a ticket that spent anything. `estimated_share` is the
/// part of `cost_usd` the runner itself estimated; a cost whose record does not
/// say whether it was estimated counts as estimated. `tokens` and
/// `median_tokens` are the reported counts, input plus output. Wall time is not
/// spend. `note`, absent when none: when the brake stopped yardd's own CI fix
/// round, `(was about to send a CI fix round for <checks>)`, which the console
/// adds to the park's `seen` (t-847). The store call that appends it sets
/// `for`, the taker, as for `parked`.
pub const SPEND_STOPPED: &str = "spend.stopped";

/// Appended by `yard unpark`: the ticket may run again.
pub const UNPARKED: &str = "unparked";

/// Appended by the Claim step under the claim, before the worktree is made,
/// when the record does not already place the ticket there: `{host}`, the host
/// the ticket runs on from then on. One with none runs on `[service] host`.
pub const PLACED: &str = "placed";

/// Appended by `yard ticket mark <id> host:<name>` on a placed ticket, in one
/// transaction with the mark and the release of every claim on the ticket; or
/// by `yardd` (`by: "yardd"`, no mark, and never with work given up), after a
/// wait for a lane (`why: "lane_wait"`) or for its host's own waiting work
/// (`why: "own_work"`): parks.md section 3. `{from, to, by, saved}`: `to` is the host it runs on from then on
/// (parks.md section 3, "Moving a placed ticket"). `saved` is the commit of the
/// `wip.saved` that follows the last job's end, `none` when no job of the
/// ticket has ended, or, with `--from-branch`, what the record shows saved:
/// `branch` when the branch was pushed, else the newest `wip.saved` commit,
/// else `none`; a move that gave work up also carries `after_job`, the last job
/// it gave up. Refused while a job of the ticket has not ended, on a
/// `workflow_edit` park, and, without `--from-branch`, unless a `wip.saved`
/// follows the last job's end. A parked ticket stays parked, and its topic gets
/// "Moved from <from> to <to> by <by>". Like `park.moved`, an annotation.
pub const PLACEMENT_MOVED: &str = "placement.moved";
