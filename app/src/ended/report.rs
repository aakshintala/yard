//! The reports waiting in `ended/` and their sending (app.md, "How the app last ended";
//! D-1488-1). Each bad end is a file of its own, `report-<id>`, kept until `yardd` takes it, at
//! most `MAX_WAITING` of them. The id is the time the file was made and a hash of its text, so
//! the names sort oldest first and a second send of a report carries the id the first did.

use std::path::{Path, PathBuf};

use super::{MAX_REPORT, REPORT, fit, now_ms};
use crate::client::picture;
use crate::client::{Fetch, Method};

/// The most reports kept on the device: the newest ones.
const MAX_WAITING: usize = 5;
const PREFIX: &str = "report-";
/// A report whose end's own files are not all removed yet. It is not sent.
const COLLECTED: &str = "collected-";
/// The line an older app put ahead of a report whose send got no answer. It is not sent.
const OLD_MAYBE: &str = "(An earlier send of this report got no answer and may have arrived: this may be its twin.)\n\n";

/// FNV-1a.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Keeps `text` as a report of its own, made at `at` milliseconds since 1970.
pub(super) fn keep(dir: &Path, text: &str, at: u128) -> std::io::Result<()> {
    write(dir, PREFIX, text, at)
}

/// Keeps `text` as the report of the end whose files are still in `dir`, for `finish`.
pub(super) fn collected(dir: &Path, text: &str, at: u128) -> std::io::Result<()> {
    write(dir, COLLECTED, text, at)
}

fn write(dir: &Path, prefix: &str, text: &str, at: u128) -> std::io::Result<()> {
    // Written beside and renamed, so a write cut short is never sent as a report.
    let tmp = dir.join("new-report.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(
        &tmp,
        dir.join(format!("{prefix}{at:013}-{:016x}", hash(text))),
    )
}

/// Removes the files `left` by the end a collected report tells of, then makes it a waiting
/// report under the same id. Each step can be repeated, so a launch ended part way is finished
/// by the next. True when no collected report is left.
pub(super) fn finish(dir: &Path, left: &[&str]) -> bool {
    named(dir, COLLECTED).into_iter().all(|(id, path)| {
        for name in left {
            let _ = std::fs::remove_file(dir.join(name));
        }
        left.iter().all(|name| !dir.join(name).exists())
            && std::fs::rename(path, dir.join(format!("{PREFIX}{id}"))).is_ok()
    })
}

/// The reports waiting in `dir`, oldest first: each one's id and file.
pub(super) fn waiting(dir: &Path) -> Vec<(String, PathBuf)> {
    named(dir, PREFIX)
}

/// The files in `dir` named `prefix` and an id, in the order of their ids.
fn named(dir: &Path, prefix: &str) -> Vec<(String, PathBuf)> {
    let mut all: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_str()?.strip_prefix(prefix)?.to_string();
            Some((id, e.path()))
        })
        .collect();
    all.sort();
    all
}

/// Gives the one `report` file an older app left an id, dated when it was last written.
pub(super) fn adopt(dir: &Path) {
    let old = dir.join(REPORT);
    let Ok(text) = std::fs::read_to_string(&old) else {
        return;
    };
    let at = std::fs::metadata(&old)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or_else(now_ms, |d| d.as_millis());
    let text = text.strip_prefix(OLD_MAYBE).unwrap_or(&text);
    if keep(dir, &fit(text, MAX_REPORT), at).is_ok() {
        let _ = std::fs::remove_file(&old);
    }
}

/// Drops all but the `MAX_WAITING` newest reports.
pub(super) fn trim(dir: &Path) {
    let all = waiting(dir);
    for (_, path) in &all[..all.len().saturating_sub(MAX_WAITING)] {
        let _ = std::fs::remove_file(path);
    }
}

/// Sends the reports waiting in `dir` to `POST <origin>/api/app-reports`, oldest first, and
/// deletes each as `yardd` takes it. The first one not taken stops the run: it and the newer
/// ones wait for the next. `yardd` makes one post of an id however often it is sent, so a send
/// that got no answer is simply sent again. Runs off the UI thread. True when one was sent.
pub fn send(fetch: &dyn Fetch, origin: &str, dir: &Path) -> bool {
    adopt(dir);
    trim(dir);
    let url = format!("{origin}/api/app-reports");
    let mut sent = false;
    for (id, path) in waiting(dir) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if text.trim().is_empty() {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let body = serde_json::json!({"id": id, "text": text}).to_string();
        if picture::write(fetch, Method::Json, &url, body.as_bytes()).is_err() {
            break;
        }
        let _ = std::fs::remove_file(&path);
        sent = true;
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::super::collect;
    use super::super::tests::{reports, scratch};
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    /// The id and text of each report written to `fake`, in order.
    fn posted(fake: &Fake) -> Vec<(String, String)> {
        fake.written()
            .iter()
            .map(|(_, url, body)| {
                assert_eq!(url, &format!("{ORIGIN}/api/app-reports"));
                let v: serde_json::Value = serde_json::from_slice(body).unwrap();
                (
                    v["id"].as_str().unwrap().to_string(),
                    v["text"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn a_report_is_sent_with_its_id_and_no_role_and_deleted_once_taken() {
        let dir = scratch("send");
        keep(&dir, "The app panicked.", 7).unwrap();
        let id = waiting(&dir)[0].0.clone();
        let fake = Fake::console();
        assert!(send(&fake, ORIGIN, &dir));
        let (_, _, body) = fake.written().pop().unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"id": id, "text": "The app panicked."})
        );
        assert!(id.len() <= 64, "{id}");
        assert!(reports(&dir).is_empty());
        assert!(!send(&fake, ORIGIN, &dir), "nothing is left to send");
    }

    #[test]
    fn each_bad_end_is_its_own_report_sent_oldest_first() {
        let dir = scratch("order");
        keep(&dir, "second", 20).unwrap();
        keep(&dir, "first", 10).unwrap();
        let fake = Fake::console();
        assert!(send(&fake, ORIGIN, &dir));
        let sent = posted(&fake);
        assert_eq!(
            sent.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert_ne!(sent[0].0, sent[1].0);
    }

    #[test]
    fn a_report_that_grows_as_json_still_fits_a_write_and_holds_up_no_other() {
        // `yardd`'s limit on a write's body (`MAX_BODY` in yard/src/service/console.rs).
        const MAX_BODY: usize = 64 * 1024;
        let every = (0..0x80u8).map(char::from).collect::<String>();
        for (n, c) in ["\u{1}", "\n", "\"", "é", "\u{1f600}", &every]
            .into_iter()
            .enumerate()
        {
            let dir = scratch(&format!("json-{n}"));
            // Ends in a letter: a log's closing blank lines are dropped.
            let long = c.repeat(MAX_REPORT) + "x";
            std::fs::write(dir.join(REPORT), &long).unwrap();
            std::fs::write(dir.join(super::super::PANIC), &long).unwrap();
            collect(&dir);
            keep(&dir, "later", now_ms() + 1000).unwrap();
            let fake = Fake::console();
            assert!(send(&fake, ORIGIN, &dir));
            let written = fake.written();
            assert_eq!(written.len(), 3);
            for (_, _, body) in &written {
                assert!(body.len() <= MAX_BODY, "{c:?}: {} bytes", body.len());
            }
            for (_, text) in &posted(&fake)[..2] {
                assert!(text.len() <= MAX_REPORT && text.ends_with("(cut short)"));
            }
        }
    }

    #[test]
    fn only_the_five_newest_reports_are_kept() {
        let dir = scratch("five");
        for n in 1..=5 {
            keep(&dir, &format!("end {n}"), n).unwrap();
        }
        std::fs::write(dir.join(super::super::EXIT), "0: newest_frame").unwrap();
        collect(&dir);
        let kept = reports(&dir);
        assert_eq!(kept.len(), 5);
        assert_eq!(kept[0], "end 2");
        assert!(kept[4].contains("newest_frame"));
    }

    #[test]
    fn a_report_yardd_refuses_is_kept_and_sent_at_the_next_launch() {
        let dir = scratch("refused");
        keep(&dir, "older", 1).unwrap();
        keep(&dir, "newer", 2).unwrap();
        // As an older `yardd`, or one with `[console] app_reports` unset, answers.
        let refusing = Fake::console();
        refusing.answer_writes(409, r#"{"error":"[console] app_reports is not set"}"#);
        assert!(!send(&refusing, ORIGIN, &dir));
        let tried = posted(&refusing);
        assert_eq!(tried.len(), 1, "the first refusal stops the run");
        assert_eq!(reports(&dir), ["older", "newer"]);

        // The next launch: nothing new ended badly, and both go, the first with its old id.
        collect(&dir);
        let fake = Fake::console();
        assert!(send(&fake, ORIGIN, &dir));
        let sent = posted(&fake);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0], tried[0]);
        assert!(reports(&dir).is_empty());
    }

    #[test]
    fn a_send_with_no_answer_is_sent_again_with_the_same_id() {
        for arrived in [true, false] {
            let dir = scratch(&format!("lost-{arrived}"));
            keep(&dir, "The app panicked.", 1).unwrap();
            let id = waiting(&dir)[0].0.clone();
            let lost = Fake::console();
            lost.lose_writes(arrived);
            assert!(!send(&lost, ORIGIN, &dir));
            assert_eq!(reports(&dir), ["The app panicked."]);
            let fake = Fake::console();
            assert!(send(&fake, ORIGIN, &dir));
            assert_eq!(posted(&fake), [(id, "The app panicked.".to_string())]);
        }
    }

    #[test]
    fn a_report_an_older_app_left_gets_an_id_at_launch_and_is_sent_once() {
        let dir = scratch("legacy");
        std::fs::write(dir.join(REPORT), format!("{OLD_MAYBE}The app panicked.")).unwrap();
        collect(&dir);
        assert!(!dir.join(REPORT).exists());
        let id = waiting(&dir)[0].0.clone();
        let fake = Fake::console();
        assert!(send(&fake, ORIGIN, &dir));
        assert!(!send(&fake, ORIGIN, &dir));
        assert_eq!(posted(&fake), [(id, "The app panicked.".to_string())]);
    }
}
