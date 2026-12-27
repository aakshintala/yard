//! Host guards (`docs/design/repos.md`, section 5): what a host reads of its
//! own disks and memory, and the floors past which it takes no new ticket
//! and starts no build. A worker reads them for its heartbeat; `yardd` reads
//! them itself for a host that runs in process.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The lanes disk's floor when no `[[disks]]` entry names it, in GB.
pub(crate) const LANES_DISK_MIN_FREE_GB: u64 = 20;

/// The default floor on available memory, in percent of the host's memory.
pub(crate) const MIN_AVAIL_MEM_PCT: u32 = 10;

pub(crate) fn default_min_avail_mem_pct() -> u32 {
    MIN_AVAIL_MEM_PCT
}

/// Free space on the lanes disk under which `yardd` clears idle worktrees'
/// build output before a launch, in GB (repos.md section 5). In effect the
/// threshold is the higher of this and the lanes disk's `min_free_gb`
/// (D-438-2).
pub(crate) const CLEAR_BELOW_GB: u64 = 30;

pub(crate) fn default_clear_below_gb() -> u64 {
    CLEAR_BELOW_GB
}

/// One `[[disks]]` entry: a disk a build writes to and its floor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DiskFloor {
    pub(crate) path: PathBuf,
    pub(crate) min_free_gb: u64,
}

/// The floors a host keeps, from `worker.toml` or, for a host that runs in
/// process, its `[hosts.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Guards {
    pub(crate) disks: Vec<DiskFloor>,
    pub(crate) min_avail_mem_pct: u32,
    /// The ceiling on the 60-second `some` memory pressure, Linux only.
    pub(crate) max_mem_pressure: Option<u32>,
    /// The ceiling on the 10-second `some` CPU pressure, Linux only
    /// (repos.md, Amendment 2026-12-12).
    pub(crate) max_cpu_pressure: Option<u32>,
    /// Free space on the lanes disk under which idle worktrees' build
    /// output is cleared before a launch.
    pub(crate) clear_below_gb: u64,
}

/// What a host read of itself, sent in each heartbeat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gauges {
    /// Each guarded disk's free space; the first is the lanes disk. A disk
    /// that could not be read is kept, marked `unreadable`, and counts as
    /// past its floor.
    pub disks: Vec<DiskGauge>,
    /// The host's memory and what a new process can have, in MB; `None`
    /// when it could not be read.
    #[serde(default)]
    pub memory: Option<Memory>,
    /// The 60-second `some` average of `/proc/pressure/memory`, rounded up
    /// so a ceiling the average is over is never read as met; Linux only.
    #[serde(default)]
    pub mem_pressure: Option<u32>,
    pub min_avail_mem_pct: u32,
    #[serde(default)]
    pub max_mem_pressure: Option<u32>,
    /// The 10-second `some` average of `/proc/pressure/cpu`, rounded up;
    /// Linux only, so a macOS host sends none and its CPU guard never
    /// holds it (repos.md, Amendment 2026-12-12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_pressure: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cpu_pressure: Option<u32>,
    /// The host's `clear_below_gb`; a worker that sends none has the default.
    #[serde(default = "default_clear_below_gb")]
    pub clear_below_gb: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskGauge {
    pub path: String,
    pub free_gb: u64,
    pub min_free_gb: u64,
    /// Whether this is the lanes disk, the one a build's directory is on.
    #[serde(default)]
    pub lanes: bool,
    /// The disk could not be read, so its `free_gb` is not known: it is past
    /// its floor until it reads again.
    #[serde(default)]
    pub unreadable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub total_mb: u64,
    pub avail_mb: u64,
}

/// A guard a host can be past: each is its own wait condition,
/// `host:<name>:disk`, `host:<name>:memory` or `host:<name>:cpu`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Limit {
    Disk,
    Memory,
    Cpu,
}

impl Limit {
    pub(crate) const ALL: [Limit; 3] = [Limit::Disk, Limit::Memory, Limit::Cpu];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Limit::Disk => "disk",
            Limit::Memory => "memory",
            Limit::Cpu => "cpu",
        }
    }

    /// The wait condition this limit on `host` opens.
    pub(crate) fn condition(self, host: &str) -> String {
        format!("host:{host}:{}", self.name())
    }
}

impl Memory {
    pub(crate) fn avail_pct(&self) -> u32 {
        match self.total_mb {
            0 => 100,
            total => (self.avail_mb.saturating_mul(100) / total) as u32,
        }
    }
}

impl Gauges {
    /// The available memory a host keeps free, in MB.
    pub(crate) fn floor_mb(&self) -> u64 {
        self.memory.map_or(0, |memory| {
            memory
                .total_mb
                .saturating_mul(u64::from(self.min_avail_mem_pct))
                / 100
        })
    }

    /// The lanes disk, when it was read.
    pub(crate) fn lanes_disk(&self) -> Option<&DiskGauge> {
        self.disks.iter().find(|disk| disk.lanes)
    }

    /// Whether the lanes disk was read with less than the clearing threshold
    /// free: idle worktrees' build output is cleared before a launch. The
    /// threshold is the higher of `clear_below_gb` and the lanes disk's
    /// `min_free_gb`, so a host its disk guard holds always clears what it
    /// can before it is held (repos.md section 5; D-438-2).
    pub(crate) fn below_clear(&self) -> bool {
        self.lanes_disk().is_some_and(|disk| {
            !disk.unreadable && disk.free_gb < self.clear_below_gb.max(disk.min_free_gb)
        })
    }

    /// Count `gb` more free on the lanes disk, as after a clear, until the
    /// host's next reading.
    pub(crate) fn freed_gb(&mut self, gb: u64) {
        if let Some(disk) = self.disks.iter_mut().find(|disk| disk.lanes) {
            disk.free_gb = disk.free_gb.saturating_add(gb);
        }
    }

    /// Why the host is past `limit`, or `None` while it is not.
    pub(crate) fn passed(&self, limit: Limit) -> Option<String> {
        match limit {
            Limit::Disk => {
                let low: Vec<String> = self
                    .disks
                    .iter()
                    .filter(|disk| disk.unreadable || disk.free_gb < disk.min_free_gb)
                    .map(|disk| match disk.unreadable {
                        true => format!("{} could not be read", disk.path),
                        false => format!(
                            "{} has {} GB free, under its {} GB floor",
                            disk.path, disk.free_gb, disk.min_free_gb
                        ),
                    })
                    .collect();
                (!low.is_empty()).then(|| low.join("; "))
            }
            Limit::Memory => {
                let mut why = Vec::new();
                if let Some(memory) = self.memory
                    && memory.avail_pct() < self.min_avail_mem_pct
                {
                    why.push(format!(
                        "{}% of memory is available, under the {}% floor",
                        memory.avail_pct(),
                        self.min_avail_mem_pct
                    ));
                }
                if let (Some(pressure), Some(most)) = (self.mem_pressure, self.max_mem_pressure)
                    && pressure > most
                {
                    why.push(format!(
                        "memory pressure is {pressure}, over the {most} ceiling"
                    ));
                }
                (!why.is_empty()).then(|| why.join("; "))
            }
            Limit::Cpu => match (self.cpu_pressure, self.max_cpu_pressure) {
                (Some(pressure), Some(most)) if pressure > most => Some(format!(
                    "CPU pressure is {pressure}, over the {most} ceiling"
                )),
                _ => None,
            },
        }
    }

    /// Whether a build start on the host waits [`START_SPACING`] after the
    /// last: when the host reads its CPU pressure (Linux), ceiling or not,
    /// so the reading the next start is admitted on includes the last
    /// one's load. A host with no reading (macOS) is paced by its `builds`
    /// cap.
    pub(crate) fn spaces_starts(&self) -> bool {
        self.cpu_pressure.is_some()
    }
}

/// How long after a build starts on a host whose CPU guard is set the next
/// build there waits (repos.md, Amendment 2026-12-12): the 10-second
/// pressure average then holds the last start's load.
pub(crate) const START_SPACING: std::time::Duration = std::time::Duration::from_secs(30);

impl Guards {
    /// The guarded disks, the lanes disk first: the entry that names
    /// `lanes`, else `lanes` at [`LANES_DISK_MIN_FREE_GB`].
    pub(crate) fn disks(&self, lanes: &Path) -> Vec<DiskFloor> {
        let mut disks = self.disks.clone();
        match disks.iter().position(|disk| disk.path == lanes) {
            Some(at) => {
                let disk = disks.remove(at);
                disks.insert(0, disk);
            }
            None => disks.insert(
                0,
                DiskFloor {
                    path: lanes.to_path_buf(),
                    min_free_gb: LANES_DISK_MIN_FREE_GB,
                },
            ),
        }
        disks
    }

    /// Read this host's disks and memory now, `lanes` being the lanes disk.
    pub(crate) fn read(&self, lanes: &Path) -> Gauges {
        let disks = self
            .disks(lanes)
            .into_iter()
            .enumerate()
            .map(|(at, disk)| {
                let free = free_gb(&disk.path);
                DiskGauge {
                    path: disk.path.display().to_string(),
                    free_gb: free.unwrap_or(0),
                    min_free_gb: disk.min_free_gb,
                    lanes: at == 0,
                    unreadable: free.is_none(),
                }
            })
            .collect();
        Gauges {
            disks,
            memory: memory(),
            mem_pressure: pressure(),
            min_avail_mem_pct: self.min_avail_mem_pct,
            max_mem_pressure: self.max_mem_pressure,
            cpu_pressure: cpu_pressure(),
            max_cpu_pressure: self.max_cpu_pressure,
            clear_below_gb: self.clear_below_gb,
        }
    }
}

/// Free space on the disk holding `path`, in whole GB: [`free_bytes`].
fn free_gb(path: &Path) -> Option<u64> {
    free_bytes(path).map(|bytes| bytes / 1_000_000_000)
}

/// Free space on the disk holding `path`, in bytes, as an unprivileged
/// process can use it. A path not made yet is read at its nearest parent
/// that exists, the disk it will be made on; any other failure is `None`.
pub(crate) fn free_bytes(path: &Path) -> Option<u64> {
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

#[cfg(target_os = "linux")]
fn memory() -> Option<Memory> {
    parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

#[cfg(target_os = "macos")]
fn memory() -> Option<Memory> {
    use std::process::Command;
    let total = Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    let total: u64 = String::from_utf8_lossy(&total.stdout).trim().parse().ok()?;
    let pages = Command::new("vm_stat").output().ok()?;
    let avail = parse_vm_stat(&String::from_utf8_lossy(&pages.stdout))?;
    Some(Memory {
        total_mb: total / 1_000_000,
        avail_mb: avail / 1_000_000,
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn memory() -> Option<Memory> {
    None
}

#[cfg(target_os = "linux")]
fn pressure() -> Option<u32> {
    parse_pressure(&std::fs::read_to_string("/proc/pressure/memory").ok()?)
}

#[cfg(not(target_os = "linux"))]
fn pressure() -> Option<u32> {
    None
}

#[cfg(target_os = "linux")]
fn cpu_pressure() -> Option<u32> {
    parse_cpu_pressure(&std::fs::read_to_string("/proc/pressure/cpu").ok()?)
}

/// macOS has no pressure file: its `builds` cap still sets its pace.
#[cfg(not(target_os = "linux"))]
fn cpu_pressure() -> Option<u32> {
    None
}

/// `MemTotal` and `MemAvailable` from `/proc/meminfo`: available, not free,
/// memory, since a host that caches files shows little free while builds
/// still fit.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_meminfo(text: &str) -> Option<Memory> {
    let field = |name: &str| -> Option<u64> {
        let line = text.lines().find(|line| line.starts_with(name))?;
        let kb: u64 = line[name.len()..]
            .trim_start_matches(':')
            .split_whitespace()
            .next()?
            .parse()
            .ok()?;
        Some(kb * 1024 / 1_000_000)
    };
    Some(Memory {
        total_mb: field("MemTotal")?,
        avail_mb: field("MemAvailable")?,
    })
}

/// The bytes a new process can have from `vm_stat`'s output: the free,
/// inactive and speculative pages times the page size.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn parse_vm_stat(text: &str) -> Option<u64> {
    let page: u64 = text
        .lines()
        .next()?
        .split("page size of ")
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let pages = |name: &str| -> Option<u64> {
        let line = text.lines().find(|line| line.starts_with(name))?;
        line.split(':')
            .nth(1)?
            .trim()
            .trim_end_matches('.')
            .parse()
            .ok()
    };
    let free = pages("Pages free")?;
    let inactive = pages("Pages inactive")?;
    let speculative = pages("Pages speculative").unwrap_or(0);
    Some((free + inactive + speculative).saturating_mul(page))
}

/// The `some` line's `avg60` from `/proc/pressure/memory`, rounded up: the
/// ceiling is a whole number, and an average over it is over it.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_pressure(text: &str) -> Option<u32> {
    some_average(text, "avg60=")
}

/// The `some` line's `avg10` from `/proc/pressure/cpu`, rounded up: the
/// 10-second average follows a build start within the start spacing.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_cpu_pressure(text: &str) -> Option<u32> {
    some_average(text, "avg10=")
}

#[cfg(any(target_os = "linux", test))]
fn some_average(text: &str, field: &str) -> Option<u32> {
    let line = text.lines().find(|line| line.starts_with("some "))?;
    let avg = line
        .split_whitespace()
        .find_map(|each| each.strip_prefix(field))?;
    let avg: f64 = avg.parse().ok()?;
    Some(avg.ceil() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gauges(avail_mb: u64) -> Gauges {
        Gauges {
            disks: Vec::new(),
            memory: Some(Memory {
                total_mb: 30_000,
                avail_mb,
            }),
            mem_pressure: None,
            min_avail_mem_pct: 10,
            max_mem_pressure: None,
            cpu_pressure: None,
            max_cpu_pressure: None,
            clear_below_gb: 0,
        }
    }

    /// Linux: a host whose page cache took all free memory still takes
    /// work while `MemAvailable` is above the floor.
    #[test]
    fn free_memory_zero_with_available_memory_above_the_floor_is_not_past_the_limit() {
        let meminfo = "MemTotal:       30000000 kB\nMemFree:               0 kB\n\
                       MemAvailable:   12000000 kB\nCached:         11000000 kB\n";
        let memory = parse_meminfo(meminfo).unwrap();
        assert_eq!(memory.total_mb, 30_720);
        assert_eq!(memory.avail_mb, 12_288);
        let mut read = gauges(0);
        read.memory = Some(memory);
        assert_eq!(read.passed(Limit::Memory), None);
    }

    /// macOS: no free pages, many inactive ones: available is above the
    /// floor.
    #[test]
    fn vm_stat_counts_free_inactive_and_speculative_pages() {
        let text = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n\
                    Pages free:                                   0.\n\
                    Pages active:                            500000.\n\
                    Pages inactive:                          400000.\n\
                    Pages speculative:                        10000.\n\
                    Pages throttled:                              0.\n";
        let avail = parse_vm_stat(text).unwrap();
        assert_eq!(avail, 410_000 * 16_384);
        let mut read = gauges(0);
        read.memory = Some(Memory {
            total_mb: 32_000,
            avail_mb: avail / 1_000_000,
        });
        assert_eq!(read.passed(Limit::Memory), None);
    }

    #[test]
    fn available_memory_under_the_floor_or_pressure_over_the_ceiling_is_past_the_limit() {
        assert!(gauges(2_000).passed(Limit::Memory).is_some());
        assert!(gauges(3_000).passed(Limit::Memory).is_none());
        let mut pressed = gauges(20_000);
        pressed.mem_pressure = parse_pressure(
            "some avg10=50.00 avg60=41.60 avg300=10.00 total=1\n\
             full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n",
        );
        assert_eq!(pressed.mem_pressure, Some(42));
        assert!(pressed.passed(Limit::Memory).is_none());
        pressed.max_mem_pressure = Some(40);
        assert!(pressed.passed(Limit::Memory).is_some());
    }

    /// 40.4 is over a ceiling of 40, and 40.00 is not.
    #[test]
    fn pressure_just_over_the_ceiling_is_past_the_limit() {
        let text = |avg: &str| format!("some avg10=0.00 avg60={avg} avg300=0.00 total=1\n");
        let mut read = gauges(20_000);
        read.max_mem_pressure = Some(40);
        read.mem_pressure = parse_pressure(&text("40.40"));
        assert!(read.passed(Limit::Memory).is_some());
        read.mem_pressure = parse_pressure(&text("40.00"));
        assert!(read.passed(Limit::Memory).is_none());
    }

    /// A disk statvfs cannot read is kept in the reading and is past its
    /// floor; a path not made yet reads at its parent.
    #[test]
    fn a_disk_that_cannot_be_read_is_past_the_disk_limit() {
        let guards = Guards {
            disks: vec![DiskFloor {
                path: PathBuf::from("/proc/self/no-such-entry/\0bad"),
                min_free_gb: 1,
            }],
            min_avail_mem_pct: 10,
            max_mem_pressure: None,
            max_cpu_pressure: None,
            clear_below_gb: 30,
        };
        let lanes = crate::testing::temp_path("gauges-not-made-yet").join("worktrees");
        let read = guards.read(&lanes);
        assert_eq!(read.disks.len(), 2);
        assert!(!read.disks[0].unreadable, "{:?}", read.disks[0]);
        assert!(read.disks[1].unreadable);
        let why = read.passed(Limit::Disk).unwrap();
        assert!(why.contains("could not be read"), "{why}");
    }

    #[test]
    fn the_lanes_disk_is_first_at_its_default_floor_unless_an_entry_names_it() {
        let lanes = Path::new("/w");
        let other = DiskFloor {
            path: PathBuf::from("/cache"),
            min_free_gb: 5,
        };
        let guards = Guards {
            disks: vec![other.clone()],
            min_avail_mem_pct: 10,
            max_mem_pressure: None,
            max_cpu_pressure: None,
            clear_below_gb: 30,
        };
        let disks = guards.disks(lanes);
        assert_eq!(disks[0].path, lanes);
        assert_eq!(disks[0].min_free_gb, LANES_DISK_MIN_FREE_GB);
        assert_eq!(disks[1], other);
        let named = Guards {
            disks: vec![
                other.clone(),
                DiskFloor {
                    path: lanes.to_path_buf(),
                    min_free_gb: 50,
                },
            ],
            ..guards
        };
        let disks = named.disks(lanes);
        assert_eq!(disks.len(), 2);
        assert_eq!((disks[0].path.as_path(), disks[0].min_free_gb), (lanes, 50));
    }

    #[test]
    fn a_disk_under_its_floor_is_past_the_disk_limit() {
        let mut read = gauges(20_000);
        read.disks = vec![DiskGauge {
            path: "/w".to_string(),
            free_gb: 19,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }];
        assert!(read.passed(Limit::Disk).unwrap().contains("19 GB free"));
        read.disks[0].free_gb = 20;
        assert_eq!(read.passed(Limit::Disk), None);
    }

    /// The clearing threshold is the higher of `clear_below_gb` and the
    /// lanes disk's `min_free_gb`: a host held for disk still clears, and
    /// `clear_below_gb` above the floor still clears early (D-438-2).
    #[test]
    fn clearing_runs_for_every_host_held_for_disk() {
        let mut read = gauges(20_000);
        read.disks = vec![DiskGauge {
            path: "/w".to_string(),
            free_gb: 40,
            min_free_gb: 50,
            lanes: true,
            unreadable: false,
        }];
        read.clear_below_gb = 30;
        assert!(read.below_clear());
        read.disks[0].free_gb = 60;
        assert!(!read.below_clear());
        read.disks[0].min_free_gb = 20;
        read.disks[0].free_gb = 25;
        assert!(read.below_clear());
        read.disks[0].free_gb = 35;
        assert!(!read.below_clear());
        read.disks[0].unreadable = true;
        read.disks[0].free_gb = 10;
        assert!(!read.below_clear());
    }

    /// The CPU guard reads the 10-second `some` average, rounded up, and
    /// holds only past a ceiling that is set; with no reading (macOS) it
    /// never holds.
    #[test]
    fn cpu_pressure_over_its_ceiling_is_past_the_cpu_limit() {
        let text = "some avg10=60.20 avg60=10.00 avg300=1.00 total=9\n\
                    full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n";
        let mut read = gauges(20_000);
        read.cpu_pressure = parse_cpu_pressure(text);
        assert_eq!(read.cpu_pressure, Some(61));
        assert_eq!(read.passed(Limit::Cpu), None, "no ceiling set");
        assert!(
            read.spaces_starts(),
            "a reading spaces starts, ceiling or not"
        );
        read.max_cpu_pressure = Some(60);
        assert!(
            read.passed(Limit::Cpu)
                .unwrap()
                .contains("CPU pressure is 61")
        );
        assert!(read.spaces_starts());
        assert_eq!(read.passed(Limit::Memory), None);
        read.max_cpu_pressure = Some(61);
        assert_eq!(read.passed(Limit::Cpu), None);
        read.max_cpu_pressure = Some(1);
        read.cpu_pressure = None;
        assert!(!read.spaces_starts(), "no reading, no spacing");
        assert_eq!(read.passed(Limit::Cpu), None, "a host with no reading");
        assert_eq!(Limit::Cpu.condition("h"), "host:h:cpu");
    }

    /// A reading from a worker that sends no CPU fields still parses.
    #[test]
    fn a_reading_without_cpu_fields_parses_with_none() {
        let read: Gauges = serde_json::from_str(r#"{"disks":[],"min_avail_mem_pct":10}"#).unwrap();
        assert_eq!((read.cpu_pressure, read.max_cpu_pressure), (None, None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_linux_host_reads_its_cpu_pressure_when_the_kernel_keeps_it() {
        let guards = Guards {
            disks: Vec::new(),
            min_avail_mem_pct: 10,
            max_mem_pressure: None,
            max_cpu_pressure: Some(50),
            clear_below_gb: 30,
        };
        let read = guards.read(crate::testing::temp_root());
        let kept = std::fs::read_to_string("/proc/pressure/cpu").is_ok();
        assert_eq!(read.cpu_pressure.is_some(), kept);
        assert_eq!(read.max_cpu_pressure, Some(50));
    }

    #[test]
    fn this_host_reads_its_own_disk() {
        let guards = Guards {
            disks: Vec::new(),
            min_avail_mem_pct: 10,
            max_mem_pressure: None,
            max_cpu_pressure: None,
            clear_below_gb: 30,
        };
        let read = guards.read(crate::testing::temp_root());
        assert_eq!(read.disks.len(), 1);
        assert!(read.disks[0].lanes);
    }
}
