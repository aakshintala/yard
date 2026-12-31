//! The name of a check, activation or Fiber job's temp dir under `check_tmp`,
//! its `TMPDIR`. Tests open Unix sockets under it, and a socket path holds at
//! most 103 bytes on macOS, 107 on Linux, so the name is short and does not
//! repeat the job's key (t-1442). Edited for how that name is made.

use super::*;

/// The longest name the temp dir functions make.
const LONGEST: usize = 12;

/// The temp dir of the check run under `key`: the job's number, then a letter
/// for each of the key's suffixes, `t` a test job, `b` a base run and `r` a
/// rerun (`t-7-check-1000-28113-test-rerun` is `28113tr`). The number is
/// unique across the store, so no two runs share a dir. A key with no number
/// gets `h` and a hash of the whole key.
///
/// Every process that asks gets the same answer: a runner started later
/// removes the dir an earlier one made.
pub(super) fn temp_dir(check_tmp: &Path, key: &str) -> PathBuf {
    let mut stem = key;
    let mut letters = String::new();
    for (suffix, letter) in [
        (RERUN_SUFFIX, 'r'),
        (BASE_SUFFIX, 'b'),
        (crate::ports::job_runner::split::TEST_SUFFIX, 't'),
    ] {
        if let Some(rest) = stem.strip_suffix(suffix) {
            stem = rest;
            letters.insert(0, letter);
        }
    }
    let name = stem
        .rsplit_once('-')
        .map(|(_, number)| number)
        .filter(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .map(|number| format!("{number}{letters}"))
        .filter(|name| name.len() <= LONGEST)
        .unwrap_or_else(|| hashed('h', key));
    check_tmp.join(name)
}

/// The temp dir of the activation under `key`: `a`, then its id, the key's
/// last number (`t-0-activation-1000-87` is `a87`). An id is one
/// activation's alone, and the letter keeps it apart from a check whose job
/// has the same number (t-1691). A key with no number gets `x` and a hash.
pub(super) fn activation_temp_dir(check_tmp: &Path, key: &str) -> PathBuf {
    private_temp_dir(check_tmp, key, 'a', 'x')
}

/// Fiber lane jobs use a separate namespace from activations and checks:
/// their numeric IDs come from a different table than activation IDs.
pub(super) fn fiber_temp_dir(check_tmp: &Path, key: &str) -> PathBuf {
    private_temp_dir(check_tmp, key, 'j', 'y')
}

fn private_temp_dir(check_tmp: &Path, key: &str, prefix: char, hash_prefix: char) -> PathBuf {
    let name = key
        .rsplit_once('-')
        .map(|(_, id)| id)
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .map(|id| format!("{prefix}{id}"))
        .filter(|name| name.len() <= LONGEST)
        .unwrap_or_else(|| hashed(hash_prefix, key));
    check_tmp.join(name)
}

/// `letter`, then an FNV-1a hash of `key`, cut to the 11 hex digits that fit
/// after it.
fn hashed(letter: char, key: &str) -> String {
    let hash = key.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    });
    format!("{letter}{:011x}", hash >> 20)
}

/// The dir a run under `key` had before t-1442, named by the whole key. A
/// run's end or stop removes one left there; nothing makes it any more.
pub(super) fn old_temp_dir(check_tmp: &Path, key: &str) -> PathBuf {
    check_tmp.join(key)
}
