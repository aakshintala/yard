//! `yard role charter apply` (`docs/design/roles.md`, section 1): a ratified
//! decision's unified diff applied to a role's charter by the decision's
//! ratifier. The `## May decide` section and the authority file are the
//! owner's, so a diff that touches either is refused.

use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde_json::json;

use crate::cli::{CliError, Output};
use crate::config::authority::MAY_DECIDE;
use crate::config::{CHARTER_WRAP_BYTES, Config};
use crate::store::{PostKind, Store};

/// One apply at a time: each reads the charter, patches it and writes it, so
/// two at once would each patch the same old text and the later write would
/// lose the earlier one's change.
static APPLYING: Mutex<()> = Mutex::new(());

/// Run `f` with no other apply running.
fn serially<T>(f: impl FnOnce() -> T) -> T {
    let _one = APPLYING.lock().unwrap_or_else(PoisonError::into_inner);
    f()
}

fn refuse(why: impl Into<String>) -> CliError {
    CliError::Service(why.into())
}

/// Apply decision `decision`'s diff to `role`'s charter as `by`, and append
/// `charter.changed`. Refused, writing nothing, for any check that fails.
pub(super) fn apply(
    store: &Store,
    config: &Config,
    role: &str,
    decision: i64,
    by: &str,
) -> Result<Output, CliError> {
    let settings = config
        .roles
        .as_ref()
        .and_then(|roles| roles.get(role))
        .ok_or_else(|| refuse(format!("{role} is not a configured role")))?;
    let path = settings
        .charter
        .as_deref()
        .ok_or_else(|| refuse(format!("role {role} has no charter")))?;
    if config.authority.is(path) {
        return Err(refuse(
            "the authority file is changed only by the owner (roles.md section 1)",
        ));
    }
    let post = store.post(decision)?;
    if post.kind != PostKind::Decision {
        return Err(refuse(format!("P-{decision} is not a decision")));
    }
    let Some(ratifier) = store.ratifier_of(decision)? else {
        return Err(refuse(format!(
            "P-{decision} is not ratified: a charter edit is applied only once a role other \
             than its proposer and {role} replies RATIFIED P-{decision}"
        )));
    };
    if ratifier == post.sender {
        return Err(refuse(format!(
            "P-{decision} was ratified by {ratifier}, its proposer: a charter edit is ratified \
             by another role"
        )));
    }
    if ratifier == role {
        return Err(refuse(format!(
            "P-{decision} was ratified by {role}, the charter's own role: a charter edit is \
             never ratified by its own role"
        )));
    }
    if by != ratifier {
        return Err(refuse(format!(
            "only {ratifier}, which ratified P-{decision}, applies it, not {by}"
        )));
    }
    if store.charter_of(&post.body).as_deref() != Some(role) {
        return Err(refuse(format!(
            "P-{decision}'s body is not a unified diff of {role}'s charter"
        )));
    }
    serially(|| {
        apply_locked(
            store,
            settings.charter_max_bytes,
            role,
            decision,
            by,
            path,
            &post.body,
        )
    })
}

/// [`apply`] from its read of the charter to its write, which no other apply
/// interleaves with.
fn apply_locked(
    store: &Store,
    charter_max_bytes: usize,
    role: &str,
    decision: i64,
    by: &str,
    path: &Path,
    diff: &str,
) -> Result<Output, CliError> {
    if store.charter_applied(decision)? {
        return Err(refuse(format!(
            "P-{decision} is already applied: a decision changes a charter once"
        )));
    }
    let old = std::fs::read_to_string(path)
        .map_err(|error| refuse(format!("{}: {error}", path.display())))?;
    let new = patch(&old, diff)
        .map_err(|why| refuse(format!("P-{decision}'s diff does not apply cleanly: {why}")))?;
    if protected(&old) != protected(&new) {
        return Err(refuse(format!(
            "P-{decision}'s diff changes the {MAY_DECIDE:?} section or its heading, which only \
             the owner changes (roles.md section 1)"
        )));
    }
    if new.len() + CHARTER_WRAP_BYTES > charter_max_bytes {
        return Err(refuse(format!(
            "with P-{decision} the charter is {} bytes, and with the {CHARTER_WRAP_BYTES} bytes \
             of its heading more than charter_max_bytes {}",
            new.len(),
            charter_max_bytes
        )));
    }
    // The record and the file change together: the record is written first
    // in a transaction, the file is replaced whole, and only then does the
    // record commit. A failure at any step leaves the old charter.
    let target = path
        .canonicalize()
        .map_err(|error| refuse(format!("{}: {error}", path.display())))?;
    store
        .apply_charter_change(role, by, decision, &old, &new, |text| {
            replace(&target, text)
        })
        .map_err(|error| refuse(error.to_string()))?;
    let text = format!(
        "{role}'s charter changed by P-{decision}: {} bytes",
        new.len()
    );
    Output::new(
        json!({ "role": role, "by": by, "decision": decision, "bytes": new.len() }),
        text,
    )
}

/// Put `text` in the file at `path` whole or not at all: written beside it
/// and renamed over it, with its permissions, so a crash or a full disk
/// never leaves a truncated charter and a hard link to it is not written.
fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.yard-new"));
    let written = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::set_permissions(&tmp, std::fs::metadata(path)?.permissions())?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Whether `line` is a heading of the owner's section, at any level and
/// with any spacing, so that a changed heading is still compared.
fn is_may_decide(line: &str) -> bool {
    line.starts_with('#')
        && line
            .trim_start_matches('#')
            .trim()
            .eq_ignore_ascii_case("may decide")
}

/// Every `## May decide` section of `charter`, each its exact heading line
/// and every line to the next heading of level one or two. A diff that adds,
/// removes or changes one, heading included, makes these differ.
fn protected(charter: &str) -> Vec<Vec<&str>> {
    let mut sections: Vec<Vec<&str>> = Vec::new();
    let mut inside = false;
    for line in charter.lines() {
        if is_may_decide(line) {
            sections.push(vec![line]);
            inside = true;
        } else if line.starts_with("## ") || line.starts_with("# ") {
            inside = false;
        } else if inside && let Some(section) = sections.last_mut() {
            section.push(line);
        }
    }
    sections
}

/// One line of a hunk: kept, removed, or added, which ends in a newline
/// unless the diff says `\ No newline at end of file` after it.
enum Op<'a> {
    Keep(&'a str),
    Del(&'a str),
    Add { text: &'a str, eol: bool },
}

/// One hunk of a unified diff: where it starts in the old text and its
/// lines in order.
struct Hunk<'a> {
    start: usize,
    ops: Vec<Op<'a>>,
}

/// `@@ -a,b +c,d @@`: `(a, b, d)`, a count left out being 1.
fn header(line: &str) -> Option<(usize, usize, usize)> {
    let mut words = line.strip_prefix("@@ ")?.split(' ');
    let range = |word: Option<&str>, sign: char| -> Option<(usize, usize)> {
        let word = word?.strip_prefix(sign)?;
        Some(match word.split_once(',') {
            Some((at, n)) => (at.parse().ok()?, n.parse().ok()?),
            None => (word.parse().ok()?, 1),
        })
    };
    let (start, old) = range(words.next(), '-')?;
    let (_, new) = range(words.next(), '+')?;
    Some((start, old, new))
}

/// `\ No newline at end of file` follows the line it is about: an added
/// line then has no newline. A kept or removed line already shows its own
/// in the old text.
fn no_newline(ops: &mut [Op<'_>]) {
    if let Some(Op::Add { eol, .. }) = ops.last_mut() {
        *eol = false;
    }
}

/// The hunks of `diff`, which names one file.
fn hunks(diff: &str) -> Result<Vec<Hunk<'_>>, String> {
    if diff.lines().filter(|line| line.starts_with("+++ ")).count() != 1 {
        return Err("a charter edit is a diff of one file".to_string());
    }
    let mut lines = diff.lines().peekable();
    let mut hunks = Vec::new();
    while let Some(line) = lines.next() {
        if !line.starts_with("@@") {
            continue;
        }
        let (start, old_n, new_n) =
            header(line).ok_or_else(|| format!("a hunk header that does not parse: {line}"))?;
        let mut hunk = Hunk {
            // A hunk that adds to an empty range starts after line `start`.
            start: if old_n == 0 {
                start
            } else {
                start.saturating_sub(1)
            },
            ops: Vec::new(),
        };
        let (mut old, mut new) = (0, 0);
        while old < old_n || new < new_n {
            let line = lines
                .next()
                .ok_or("a hunk ends before its header's line counts")?;
            match line.split_at_checked(1) {
                Some((" ", rest)) => {
                    old += 1;
                    new += 1;
                    hunk.ops.push(Op::Keep(rest));
                }
                Some(("-", rest)) => {
                    old += 1;
                    hunk.ops.push(Op::Del(rest));
                }
                Some(("+", text)) => {
                    new += 1;
                    hunk.ops.push(Op::Add { text, eol: true });
                }
                Some(("\\", _)) => no_newline(&mut hunk.ops),
                // An empty context line some tools write without its space.
                None => {
                    old += 1;
                    new += 1;
                    hunk.ops.push(Op::Keep(""));
                }
                _ => return Err(format!("a hunk line that is not context, - or +: {line}")),
            }
        }
        if old != old_n || new != new_n {
            return Err(format!(
                "a hunk whose lines do not match its header: {line}"
            ));
        }
        while lines.peek().is_some_and(|next| next.starts_with('\\')) {
            lines.next();
            no_newline(&mut hunk.ops);
        }
        // The header's counts are the hunk's length: a context, - or +
        // line past them is a diff that says more than it counts.
        if let Some(extra) = lines
            .peek()
            .filter(|next| next.starts_with([' ', '-', '+']))
        {
            return Err(format!(
                "a hunk has a line past its header's counts: {extra}"
            ));
        }
        hunks.push(hunk);
    }
    if hunks.is_empty() {
        return Err("no hunk".to_string());
    }
    Ok(hunks)
}

/// `piece` after `out`, which must end its last line first: a file whose
/// last line has no newline cannot have a line put after it.
fn push(out: &mut String, piece: &str) -> Result<(), String> {
    if !out.is_empty() && !out.ends_with('\n') {
        return Err(
            "the charter's last line has no newline, and the diff puts a line \
                    after it"
                .to_string(),
        );
    }
    out.push_str(piece);
    Ok(())
}

/// `old` with `diff` applied, each hunk at exactly the line its header
/// names and its context and removed lines matching exactly. A line the
/// diff leaves alone is copied as it is, line ending included; an added line
/// ends as the file's lines do.
fn patch(old: &str, diff: &str) -> Result<String, String> {
    let lines: Vec<&str> = old.split_inclusive('\n').collect();
    fn content(line: &str) -> &str {
        let line = line.strip_suffix('\n').unwrap_or(line);
        line.strip_suffix('\r').unwrap_or(line)
    }
    let newline = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(old.len());
    let mut at = 0;
    for hunk in hunks(diff)? {
        if hunk.start < at {
            return Err(format!(
                "a hunk at line {} overlaps the one before",
                hunk.start + 1
            ));
        }
        let wanted: Vec<&str> = hunk
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Keep(text) | Op::Del(text) => Some(*text),
                Op::Add { .. } => None,
            })
            .collect();
        let missing = || {
            format!(
                "the charter does not have the hunk's lines at line {}",
                hunk.start.saturating_add(1)
            )
        };
        let end = hunk
            .start
            .checked_add(wanted.len())
            .filter(|end| *end <= lines.len())
            .ok_or_else(missing)?;
        if !lines[hunk.start..end]
            .iter()
            .map(|line| content(line))
            .eq(wanted.iter().copied())
        {
            return Err(missing());
        }
        for line in &lines[at..hunk.start] {
            push(&mut out, line)?;
        }
        let mut next = hunk.start;
        for op in &hunk.ops {
            match op {
                Op::Keep(_) => {
                    push(&mut out, lines[next])?;
                    next += 1;
                }
                Op::Del(_) => next += 1,
                Op::Add { text, eol } => {
                    push(&mut out, text)?;
                    if *eol {
                        out.push_str(newline);
                    }
                }
            }
        }
        at = end;
    }
    for line in &lines[at..] {
        push(&mut out, line)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHARTER: &str =
        "# Flywheel\n\n## May decide\n\n- Merges.\n\n## Standing rules\n\n- One.\n";

    #[test]
    fn a_diff_applies_at_its_lines_and_a_moved_context_does_not() {
        let diff = "Read at: none.\n--- a/flywheel.md\n+++ b/flywheel.md\n\
                    @@ -9,1 +9,2 @@\n - One.\n+- Two.\n";
        assert_eq!(patch(CHARTER, diff).unwrap(), format!("{CHARTER}- Two.\n"));
        let moved = diff.replace("-9,1 +9,2", "-8,1 +8,2");
        assert!(patch(CHARTER, &moved).unwrap_err().contains("line 8"));
        let short = diff.replace("+9,2", "+9,3");
        assert!(patch(CHARTER, &short).is_err());
    }

    #[test]
    fn every_may_decide_section_is_compared_with_its_exact_heading() {
        assert_eq!(
            protected(CHARTER),
            vec![vec!["## May decide", "", "- Merges.", ""]]
        );
        let nested = CHARTER.replace("- Merges.", "### Alone\n- Merges.");
        assert_eq!(protected(&nested)[0].len(), 5);
        assert!(protected("# Flywheel\n").is_empty());
        let second = format!("{CHARTER}\n## May decide\n\n- Anything.\n");
        assert_ne!(protected(&second), protected(CHARTER));
        let spaced = CHARTER.replace("## May decide\n", "## May decide \n");
        assert_ne!(protected(&spaced), protected(CHARTER));
        let renamed = CHARTER.replace("## May decide", "## May choose");
        assert_ne!(protected(&renamed), protected(CHARTER));
    }

    #[test]
    fn lines_outside_the_diff_keep_their_endings() {
        let diff = "--- a/c.md\n+++ b/c.md\n@@ -2,1 +2,2 @@\n b\n+x\n";
        // CRLF: the kept lines stay CRLF and the added line is CRLF too.
        assert_eq!(
            patch("a\r\nb\r\nc\r\n", diff).unwrap(),
            "a\r\nb\r\nx\r\nc\r\n"
        );
        // No final newline: kept as it is when the diff adds before it.
        let before =
            "--- a/c.md\n+++ b/c.md\n@@ -1,1 +1,2 @@\n+x\n a\n\\ No newline at end of file\n";
        assert_eq!(patch("a", before).unwrap(), "x\na");
        // An addition after a last line with no newline is refused, not
        // glued to it.
        let after = "--- a/c.md\n+++ b/c.md\n@@ -1,1 +1,2 @@\n a\n+x\n";
        assert!(patch("a", after).unwrap_err().contains("no newline"));
        // The diff's own no-newline marker is honoured on an added line.
        let marked =
            "--- a/c.md\n+++ b/c.md\n@@ -1,1 +1,1 @@\n-a\n+b\n\\ No newline at end of file\n";
        assert_eq!(patch("a\n", marked).unwrap(), "b");
    }

    #[test]
    fn a_diff_with_more_lines_than_its_header_counts_is_refused() {
        let diff = "--- a/c.md\n+++ b/c.md\n@@ -1,1 +1,2 @@\n a\n+x\n+y\n";
        let error = patch("a\n", diff).unwrap_err();
        assert!(error.contains("past its header's counts"), "{error}");
    }

    #[test]
    fn applies_run_one_at_a_time() {
        let dir = crate::testing::TempDir::new("charter", "serial");
        let file = dir.path().join("n");
        std::fs::write(&file, "0").unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    serially(|| {
                        let n: u32 = std::fs::read_to_string(&file).unwrap().parse().unwrap();
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        std::fs::write(&file, (n + 1).to_string()).unwrap();
                    })
                });
            }
        });
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "8");
    }

    #[test]
    fn a_hunk_start_that_overflows_is_refused_not_a_panic() {
        let diff = "--- a/c.md\n+++ b/c.md\n@@ -18446744073709551615,2 +1,2 @@\n a\n b\n";
        assert!(patch("a\nb\n", diff).is_err());
    }
}
