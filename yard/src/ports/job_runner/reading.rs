//! A reading of the host a job ran on, taken where it ran.

use std::path::Path;

/// Available memory, free swap and free disk on the filesystem of `path`,
/// read on this host now: the one that ran the job. A part that cannot be read
/// says so.
pub(crate) fn host_reading(path: &Path) -> String {
    let run = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok();
    let field = |name: &str| {
        meminfo.as_deref().and_then(|info| {
            info.lines()
                .find_map(|line| line.strip_prefix(name))
                .map(|rest| rest.trim().to_string())
        })
    };
    let (memory, swap) = match &meminfo {
        Some(_) => (field("MemAvailable:"), field("SwapFree:")),
        // macOS: free plus inactive pages, and the swap line of sysctl.
        None => {
            let memory = run("vm_stat", &[]).and_then(|stat| {
                let pages = |name: &str| -> Option<u64> {
                    stat.lines()
                        .find_map(|line| line.strip_prefix(name))
                        .and_then(|n| n.trim().trim_end_matches('.').parse().ok())
                };
                let size: u64 = stat
                    .split("page size of ")
                    .nth(1)
                    .and_then(|rest| rest.split_whitespace().next())
                    .and_then(|n| n.parse().ok())?;
                let free = pages("Pages free:")? + pages("Pages inactive:")?;
                Some(format!("{} MB", free * size / (1024 * 1024)))
            });
            let swap = run("sysctl", &["-n", "vm.swapusage"]).and_then(|usage| {
                usage
                    .split("free = ")
                    .nth(1)
                    .and_then(|rest| rest.split_whitespace().next())
                    .map(str::to_string)
            });
            (memory, swap)
        }
    };
    let disk = match path.exists() {
        false => Some(format!("not read: {} is not on this host", path.display())),
        true => path
            .to_str()
            .and_then(|path| run("df", &["-Pk", path]))
            .and_then(|df| {
                let available = df
                    .lines()
                    .nth(1)?
                    .split_whitespace()
                    .nth(3)?
                    .parse::<u64>()
                    .ok()?;
                Some(format!("{} MB", available / 1024))
            }),
    };
    let shown = |part: Option<String>| part.unwrap_or_else(|| "unknown".to_string());
    format!(
        "available memory {}, free swap {}, free disk {}",
        shown(memory),
        shown(swap),
        shown(disk)
    )
}
