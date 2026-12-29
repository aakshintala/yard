//! Slot freeing, retries and detached hand-off. Edit this module when a slot
//! is returned or its freer retries and reports failures.

use super::*;

/// Errors which make a free impossible rather than merely delayed.
pub(super) fn permanent_free_error(error: &CliError) -> bool {
    match error {
        CliError::Config(crate::config::ConfigError::Read { source, .. }) => {
            matches!(
                source.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            )
        }
        CliError::Usage(message) => {
            message.starts_with("slot freer: directory missing:")
                || message == OWNER_GONE
                || message
                    == "name the config with --config or YARD_CONFIG, or the network API with YARD_URL"
                || message.starts_with("token file ")
                    && (message.contains("No such file") || message.contains("Not a directory"))
        }
        CliError::Service(message) => {
            let text = message.to_ascii_lowercase();
            text == "unauthorized"
                || text.contains("may not take a build slot")
                || text.contains("only its own slot")
                || text.contains("only") && text.contains("own job's builds")
                || text.contains("already freed")
                || (text.contains("slot") || text.contains("key"))
                    && (text.contains("unknown")
                        || text.contains("not found")
                        || text.contains("not a slot run's key")
                        || text.contains("was given back before its guard claimed it"))
        }
        _ => false,
    }
}

const FREER_PAUSE: Duration = Duration::from_secs(10);
pub(super) const FREER_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Append the last error to a private, persistent per-user log. The log is
/// outside a job's temporary directory, which may disappear with the job.
pub(super) fn record_freer_error(key: &str, error: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let Some(home) = std::env::var_os("HOME") else {
        let _ = writeln!(
            std::io::stderr(),
            "yard slot-guard: cannot record {key}: HOME is unset: {error}"
        );
        return;
    };
    let dir = PathBuf::from(home).join(".yard");
    let result = std::fs::create_dir_all(&dir).and_then(|()| {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(dir.join("slot-freer.log"))?;
        writeln!(
            file,
            "{}",
            serde_json::json!({"key": key, "error": error, "at_ms": wall_ms()})
        )
    });
    if let Err(problem) = result {
        let _ = writeln!(
            std::io::stderr(),
            "yard slot-guard: cannot record {key}: {problem}; last error: {error}"
        );
    } else {
        let _ = writeln!(std::io::stderr(), "yard slot-guard: freer {key}: {error}");
    }
}

/// Retry until success, a permanent error, or `age`; the clock and pause are
/// supplied separately so the deadline can be tested without waiting a day.
pub(super) fn freer_retry(
    age: Duration,
    pause: Duration,
    now: impl Fn() -> Duration,
    mut sleep: impl FnMut(Duration),
    mut attempt: impl FnMut() -> Result<(), CliError>,
) -> Result<(), String> {
    let start = now();
    loop {
        let left = age.saturating_sub(now().saturating_sub(start));
        if left.is_zero() {
            return Err("freer age limit reached before a request".to_string());
        }
        match attempt() {
            Ok(()) => return Ok(()),
            Err(error) => {
                let message = error.to_string();
                if permanent_free_error(&error) {
                    return Err(message);
                }
                let left = age.saturating_sub(now().saturating_sub(start));
                if left.is_zero() {
                    return Err(format!("freer age limit reached; last error: {message}"));
                }
                sleep(pause.min(left));
                if now().saturating_sub(start) >= age {
                    return Err(format!("freer age limit reached; last error: {message}"));
                }
            }
        }
    }
}

/// Wait at most `age` even when the worker is blocked in a request.
fn wait_for_freer(
    rx: &Receiver<Result<(), String>>,
    age: Duration,
    last: &std::sync::Mutex<Option<String>>,
) -> Result<(), String> {
    rx.recv_timeout(age).unwrap_or_else(|_| {
        let last = last
            .lock()
            .ok()
            .and_then(|last| last.clone())
            .unwrap_or_else(|| "yardd did not answer the free".to_string());
        Err(format!("freer age limit reached; last error: {last}"))
    })
}

/// The arguments `yard slot free` takes after the key for a build whose peak
/// memory was measured.
pub(super) fn peak_args(peak_mem_mb: Option<u32>) -> Vec<String> {
    peak_mem_mb
        .map(|mb| vec!["--peak-mem-mb".to_string(), mb.to_string()])
        .unwrap_or_default()
}

/// The arguments of the freer `slot-guard` hands off to: `--free <key>
/// <config>`, then the build's peak memory in MB when one was measured.
pub(super) fn freer_args(
    key: &str,
    config: &std::ffi::OsStr,
    peak_mem_mb: Option<u32>,
) -> Vec<std::ffi::OsString> {
    let mut args = vec!["--free".into(), key.into(), config.to_os_string()];
    args.extend(peak_mem_mb.map(|mb| std::ffi::OsString::from(mb.to_string())));
    args
}

/// What a freer's [`freer_args`] name: the key, the config and the peak
/// memory; `None` when `args` are not a freer's.
pub(super) fn freer_of(
    args: &[std::ffi::OsString],
) -> Option<(String, &std::ffi::OsStr, Option<u32>)> {
    let [flag, key, config, peak @ ..] = args else {
        return None;
    };
    if flag != "--free" {
        return None;
    }
    let peak = match peak {
        [] => None,
        [mb] => Some(mb.to_str()?.parse().ok()?),
        _ => return None,
    };
    Some((key.to_string_lossy().into_owned(), config, peak))
}

/// Free `key` as the guard does once its command's group is gone. A few
/// quick tries answer the caller at once; when yardd stays out of reach a
/// freer of its own, in a session apart, goes on asking until it answers, so
/// the slot is never left held for want of three tries. `peak_mem_mb`, the
/// build's measured peak memory, goes with both, so a build freed after an
/// outage keeps its figure.
pub(super) fn free_slot(key: &str, config: &std::ffi::OsStr, peak_mem_mb: Option<u32>, exe: &Path) {
    let peak = peak_args(peak_mem_mb);
    let mut permanent = None;
    let freed = retried(3, Duration::from_secs(1), || {
        let result = slot_call(config, "free", key, &peak);
        if let Err(error) = &result
            && permanent_free_error(error)
        {
            permanent = Some(error.to_string());
        }
        result
    });
    if let Some(error) = permanent {
        record_freer_error(key, &error);
    } else {
        free_or_hand_off(|| freed, || start_freer(key, config, peak_mem_mb, exe));
    }
}

/// Free through `try_free`; when it fails, `hand_off` to the freer.
pub(super) fn free_or_hand_off(try_free: impl FnOnce() -> bool, hand_off: impl FnOnce()) {
    if !try_free() {
        hand_off();
    }
}

/// Tests set this to a file where a guard records each detached freer pid.
const FREER_PID_ENV: &str = "YARD_TEST_FREER_PID";

/// Start the detached freer of `key`.
fn start_freer(key: &str, config: &std::ffi::OsStr, peak_mem_mb: Option<u32>, exe: &Path) {
    let mut freer = Process::new(exe);
    freer
        .arg("slot-guard")
        .args(freer_args(key, config, peak_mem_mb))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid takes no arguments and only changes the new child's
    // session; it is async-signal-safe.
    unsafe {
        freer.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    match freer.spawn() {
        Ok(child) => {
            if let Some(path) = std::env::var_os(FREER_PID_ENV) {
                use std::io::Write;
                let result = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .and_then(|mut file| writeln!(file, "{}", child.id()));
                if let Err(error) = result {
                    eprintln!("yard slot-guard: recording the freer pid: {error}");
                }
            }
        }
        Err(error) => eprintln!("yard slot-guard: starting the freer of {key}: {error}"),
    }
}

/// Run the freer's request worker and enforce its deadline even if it blocks.
pub(super) fn run_freer(
    key: String,
    config: &std::ffi::OsStr,
    peak: Option<u32>,
    age: Duration,
    record: impl Fn(&str, &str),
) -> i32 {
    let peak = peak_args(peak);
    let (tx, rx) = mpsc::sync_channel(1);
    let last = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let last_ask = last.clone();
    let (asked_key, asked_config) = (key.clone(), config.to_os_string());
    std::thread::spawn(move || {
        let start = Instant::now();
        let freed = freer_retry(
            age,
            FREER_PAUSE,
            || start.elapsed(),
            std::thread::sleep,
            || {
                let result = slot_call(&asked_config, "free", &asked_key, &peak);
                if let Err(error) = &result
                    && let Ok(mut last) = last_ask.lock()
                {
                    *last = Some(error.to_string());
                }
                result
            },
        );
        let _ = tx.send(freed);
    });
    match wait_for_freer(&rx, age, &last) {
        Ok(()) => {
            if let Some(error) = last.lock().ok().and_then(|last| last.clone()) {
                record(&key, &format!("freed after earlier error: {error}"));
            }
            0
        }
        Err(error) => {
            record(&key, &error);
            1
        }
    }
}
