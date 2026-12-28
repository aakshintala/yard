//! What the CI verdict reads and writes (ci-throughput.md section 1): the
//! open PRs against main, the runs a commit started, a run's artifact,
//! unzipped, and the `yard/ci` status.

use std::collections::BTreeMap;
use std::io::Read;

use super::*;
use crate::ports::github::{ArtifactFiles, CommitRun, OpenPull, RunAttempt};

/// The commit status context the verdict is posted under.
pub(crate) const CI_CONTEXT: &str = "yard/ci";

/// The files of an artifact the verdict reads; any other is skipped.
const READ_FILES: [&str; 2] = ["junit.xml", "binaries.json"];

/// The largest artifact downloaded, and the largest file read out of it.
const ARTIFACT_LIMIT: u64 = 64 * 1024 * 1024;

impl LiveGitHub {
    pub(super) fn list_commit_runs(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Vec<CommitRun>, PortError> {
        #[derive(Deserialize)]
        struct Listed {
            id: i64,
            #[serde(default)]
            run_attempt: Option<u32>,
            #[serde(default)]
            name: Option<String>,
            #[serde(default)]
            event: String,
            status: String,
            conclusion: Option<String>,
        }
        #[derive(Deserialize)]
        struct Runs {
            workflow_runs: Vec<Listed>,
        }
        // Every page: a run left out of a page could be the one that failed.
        let runs = self.every_page(
            repo,
            "/repos/{owner}/{repo}/actions/runs",
            &format!(
                "/repos/{repo}/actions/runs?{}",
                query(&[("head_sha", commit)])
            ),
            &format!("list the runs on {commit}"),
            |runs: Runs| runs.workflow_runs,
        )?;
        Ok(runs
            .into_iter()
            .map(|run| CommitRun {
                workflow: run.name.unwrap_or_default(),
                run: RunAttempt {
                    run: run.id,
                    attempt: run.run_attempt.unwrap_or(1),
                },
                event: run.event,
                status: run.status,
                conclusion: run.conclusion,
            })
            .collect())
    }

    /// Every open PR against `base` (all bases when empty), every page. A
    /// head whose repo is not `repo` (a fork's, or one deleted) is marked `fork`.
    pub(super) fn list_open_prs(&self, repo: &str, base: &str) -> Result<Vec<OpenPull>, PortError> {
        #[derive(Deserialize)]
        struct HeadRepo {
            full_name: String,
        }
        #[derive(Deserialize)]
        struct ListedHead {
            sha: String,
            #[serde(rename = "ref")]
            branch: String,
            #[serde(default)]
            repo: Option<HeadRepo>,
        }
        #[derive(Deserialize)]
        struct Listed {
            number: i64,
            head: ListedHead,
        }
        let mut pairs = vec![("state", "open")];
        if !base.is_empty() {
            pairs.push(("base", base));
        }
        let pulls = self.every_page(
            repo,
            "/repos/{owner}/{repo}/pulls",
            &format!("/repos/{repo}/pulls?{}", query(&pairs)),
            &format!("list the open PRs against {base}"),
            |pulls: Vec<Listed>| pulls,
        )?;
        Ok(pulls
            .into_iter()
            .map(|pull| OpenPull {
                number: PrNumber(pull.number),
                fork: !pull
                    .head
                    .repo
                    .is_some_and(|head| head.full_name.eq_ignore_ascii_case(repo)),
                head: CommitSha(pull.head.sha),
                branch: pull.head.branch,
            })
            .collect())
    }

    pub(super) fn read_artifact(
        &self,
        repo: &str,
        at: RunAttempt,
        name: &str,
    ) -> Result<Option<ArtifactFiles>, PortError> {
        let run = at.run;
        // An artifact carries no attempt, only when it was made: it is the
        // attempt's if made after the attempt started.
        #[derive(Deserialize)]
        struct Attempt {
            run_started_at: Option<String>,
        }
        let what = format!("read run {run} attempt {}", at.attempt);
        let started: Attempt = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/actions/runs/{run_id}/attempts/{attempt}",
                &format!("/repos/{repo}/actions/runs/{run}/attempts/{}", at.attempt),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        let Some(started) = started.run_started_at else {
            return Err(failed(format!("{what}: GitHub gave no start time")));
        };
        #[derive(Deserialize)]
        struct Artifacts {
            artifacts: Vec<ListedArtifact>,
        }
        let what = format!("list run {run}'s artifact {name}");
        let listed: Artifacts = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/actions/runs/{run_id}/artifacts",
                &format!(
                    "/repos/{repo}/actions/runs/{run}/artifacts?{}",
                    query(&[("name", name), ("per_page", "100")])
                ),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        let Some(artifact) = this_attempts(listed.artifacts, name, &started) else {
            return Ok(None);
        };
        if artifact.expired {
            return Err(failed(format!("run {run}'s artifact {name} has expired")));
        }
        // The archive is binary, which the call path reads as text: it is
        // fetched on its own, and GitHub's redirect to storage followed
        // without the token.
        let token = self.token(App::Agents, repo)?;
        let url = format!(
            "{}/repos/{repo}/actions/artifacts/{}/zip",
            self.config.api.trim_end_matches('/'),
            artifact.id
        );
        let mut response = exchange(&self.http, &token, "GET", &url, None)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(failed(format!(
                "download run {run}'s artifact {name}: GitHub answered {status}"
            )));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(ARTIFACT_LIMIT)
            .read_to_vec()
            .map_err(|error| {
                unavailable(format!("download run {run}'s artifact {name}: {error}"))
            })?;
        unzip_text(&bytes, &READ_FILES)
            .map(Some)
            .map_err(|why| failed(format!("run {run}'s artifact {name}: {why}")))
    }

    pub(super) fn post_verdict(
        &self,
        repo: &str,
        commit: &CommitSha,
        state: &str,
        description: &str,
    ) -> Result<(), PortError> {
        self.call(
            App::Reviewer,
            repo,
            "POST",
            "/repos/{owner}/{repo}/statuses/{sha}",
            &format!("/repos/{repo}/statuses/{commit}"),
            Some(&json!({
                "state": state,
                "context": CI_CONTEXT,
                "description": description,
            })),
        )?
        .expect_ok(&format!("post the CI verdict on {commit}"))?;
        Ok(())
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Result<usize, String> {
    bytes
        .get(at..at + 2)
        .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
        .ok_or_else(|| "the zip is cut short".to_string())
}

fn u32_at(bytes: &[u8], at: usize) -> Result<usize, String> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
        .ok_or_else(|| "the zip is cut short".to_string())
}

/// The files of a zip whose base name is one of `wanted`, as text, by base
/// name. Stored and deflated entries are read; any other method, or a file
/// that is not UTF-8, is an error.
pub(super) fn unzip_text(bytes: &[u8], wanted: &[&str]) -> Result<ArtifactFiles, String> {
    const END: u32 = 0x0605_4b50;
    const CENTRAL: usize = 0x0201_4b50;
    const LOCAL: usize = 0x0403_4b50;
    let end = (0..bytes.len().saturating_sub(21))
        .rev()
        .find(|&at| bytes[at..at + 4] == END.to_le_bytes())
        .ok_or("not a zip: no end of central directory")?;
    let count = u16_at(bytes, end + 10)?;
    let mut at = u32_at(bytes, end + 16)?;
    let mut files = BTreeMap::new();
    for _ in 0..count {
        if u32_at(bytes, at)? != CENTRAL {
            return Err("the zip's central directory is broken".to_string());
        }
        let method = u16_at(bytes, at + 10)?;
        let compressed = u32_at(bytes, at + 20)?;
        let name_len = u16_at(bytes, at + 28)?;
        let extra_len = u16_at(bytes, at + 30)?;
        let comment_len = u16_at(bytes, at + 32)?;
        let local = u32_at(bytes, at + 42)?;
        let name = bytes
            .get(at + 46..at + 46 + name_len)
            .ok_or("the zip is cut short")?;
        let name = String::from_utf8_lossy(name).to_string();
        at += 46 + name_len + extra_len + comment_len;
        let base = name.rsplit('/').next().unwrap_or(&name);
        if !wanted.contains(&base) {
            continue;
        }
        if u32_at(bytes, local)? != LOCAL {
            return Err(format!("{name}: its local header is broken"));
        }
        let start = local + 30 + u16_at(bytes, local + 26)? + u16_at(bytes, local + 28)?;
        let data = bytes
            .get(start..start + compressed)
            .ok_or("the zip is cut short")?;
        let mut text = Vec::new();
        match method {
            0 => text.extend_from_slice(data),
            8 => {
                flate2::read::DeflateDecoder::new(data)
                    .take(ARTIFACT_LIMIT)
                    .read_to_end(&mut text)
                    .map_err(|error| format!("{name}: {error}"))?;
            }
            other => return Err(format!("{name}: compression method {other} is not read")),
        }
        let text = String::from_utf8(text).map_err(|_| format!("{name} is not UTF-8"))?;
        files.insert(base.to_string(), text);
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip of `files`, stored or deflated, as `zip` writes one.
    fn zip(files: &[(&str, &str, bool)]) -> Vec<u8> {
        use std::io::Write;
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, text, deflate) in files {
            let data = if *deflate {
                let mut encoder =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                encoder.write_all(text.as_bytes()).unwrap();
                encoder.finish().unwrap()
            } else {
                text.as_bytes().to_vec()
            };
            let method: u16 = if *deflate { 8 } else { 0 };
            let offset = out.len() as u32;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&data);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(text.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn an_artifact_zip_gives_its_report_and_binary_list() {
        let bytes = zip(&[
            ("junit.xml", "<testsuites/>", true),
            ("nested/binaries.json", "{}", false),
            ("other.txt", "skipped", false),
        ]);
        let files = unzip_text(&bytes, &READ_FILES).unwrap();
        assert_eq!(files.get("junit.xml").unwrap(), "<testsuites/>");
        assert_eq!(files.get("binaries.json").unwrap(), "{}");
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn a_cut_zip_is_an_error() {
        let bytes = zip(&[("junit.xml", "<testsuites/>", true)]);
        assert!(unzip_text(&bytes[..10], &READ_FILES).is_err());
    }

    #[test]
    fn only_an_upload_made_since_the_attempt_started_is_its_artifact() {
        let listed = |id, name: &str, made: &str| ListedArtifact {
            id,
            name: name.to_string(),
            expired: false,
            created_at: Some(made.to_string()),
        };
        let all = vec![
            listed(12, "yard-junit-linux", "2026-01-01T10:05:00Z"),
            listed(50, "other", "2026-01-01T12:05:00Z"),
            listed(41, "yard-junit-linux", "2026-01-01T12:10:00Z"),
            listed(60, "yard-junit-linux", "2026-01-01T14:10:00Z"),
        ];
        let pick = |all: Vec<ListedArtifact>, started: &str| {
            this_attempts(all, "yard-junit-linux", started).map(|a| a.id)
        };
        // Attempt 2 started at 12:00: its upload, not attempt 1's, and not a
        // later attempt's.
        assert_eq!(pick(all, "2026-01-01T12:00:00Z"), Some(41));
        // Attempt 2 uploaded nothing: attempt 1's upload is not accepted.
        let first_only = vec![listed(12, "yard-junit-linux", "2026-01-01T10:05:00Z")];
        assert_eq!(pick(first_only, "2026-01-01T12:00:00Z"), None);
        // An upload with no creation time cannot be tied to an attempt.
        let undated = ListedArtifact {
            created_at: None,
            ..listed(7, "yard-junit-linux", "")
        };
        assert_eq!(pick(vec![undated], "2026-01-01T12:00:00Z"), None);
    }
}

#[derive(Deserialize)]
struct ListedArtifact {
    id: i64,
    name: String,
    #[serde(default)]
    expired: bool,
    #[serde(default)]
    created_at: Option<String>,
}

/// A rerun uploads the name again and GitHub keeps both. The attempt's own
/// is the earliest made since it started (`started` and `created_at` are
/// both UTC `Z` timestamps, which order as text); with none, the attempt
/// uploaded none, and an earlier attempt's is not taken for it.
fn this_attempts(listed: Vec<ListedArtifact>, name: &str, started: &str) -> Option<ListedArtifact> {
    listed
        .into_iter()
        .filter(|a| a.name == name)
        .filter(|a| a.created_at.as_deref().is_some_and(|made| made >= started))
        .min_by(|a, b| (&a.created_at, a.id).cmp(&(&b.created_at, b.id)))
}
