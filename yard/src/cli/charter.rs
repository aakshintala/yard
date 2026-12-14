//! `yard role charter apply` (`docs/design/roles.md`, section 1): a ratified
//! decision's unified diff applied to a role's charter by the decision's
//! ratifier. The `## May decide` section and the authority file are the
//! owner's, so a diff that touches either is refused.

use serde_json::json;

use super::{CliError, Output};
use crate::config::authority::MAY_DECIDE;
use crate::config::{CHARTER_WRAP_BYTES, Config};
use crate::store::{PostKind, Store};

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
    let old = std::fs::read_to_string(path)
        .map_err(|error| refuse(format!("{}: {error}", path.display())))?;
    let new = patch(&old, &post.body)
        .map_err(|why| refuse(format!("P-{decision}'s diff does not apply cleanly: {why}")))?;
    if may_decide(&old) != may_decide(&new) {
        return Err(refuse(format!(
            "P-{decision}'s diff changes the {MAY_DECIDE:?} section, which only the owner \
             changes (roles.md section 1)"
        )));
    }
    if new.len() + CHARTER_WRAP_BYTES > settings.charter_max_bytes {
        return Err(refuse(format!(
            "with P-{decision} the charter is {} bytes, and with the {CHARTER_WRAP_BYTES} bytes \
             of its heading more than charter_max_bytes {}",
            new.len(),
            settings.charter_max_bytes
        )));
    }
    std::fs::write(path, &new).map_err(|error| refuse(format!("{}: {error}", path.display())))?;
    if let Err(error) = store.record_charter_changed(role, by, decision, new.len(), &old) {
        // Without its record the edit is not applied: put the old text back.
        let _ = std::fs::write(path, &old);
        return Err(error.into());
    }
    let text = format!(
        "{role}'s charter changed by P-{decision}: {} bytes",
        new.len()
    );
    Output::new(
        json!({ "role": role, "by": by, "decision": decision, "bytes": new.len() }),
        text,
    )
}

/// The `## May decide` section of `charter`: its heading and every line
/// to the next heading of level one or two; `None` without one.
fn may_decide(charter: &str) -> Option<Vec<&str>> {
    let mut lines = charter.lines();
    lines.find(|line| line.trim_end() == MAY_DECIDE)?;
    let body = lines.take_while(|line| !(line.starts_with("## ") || line.starts_with("# ")));
    Some(body.collect())
}

/// One hunk of a unified diff: where it starts in the old text, the old
/// lines it needs and the new lines it puts in their place.
struct Hunk<'a> {
    start: usize,
    old: Vec<&'a str>,
    new: Vec<&'a str>,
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

/// The hunks of `diff`, which names one file.
fn hunks(diff: &str) -> Result<Vec<Hunk<'_>>, String> {
    if diff.lines().filter(|line| line.starts_with("+++ ")).count() != 1 {
        return Err("a charter edit is a diff of one file".to_string());
    }
    let mut lines = diff.lines();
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
            old: Vec::new(),
            new: Vec::new(),
        };
        while hunk.old.len() < old_n || hunk.new.len() < new_n {
            let line = lines
                .next()
                .ok_or("a hunk ends before its header's line counts")?;
            match line.split_at_checked(1) {
                Some((" ", rest)) => {
                    hunk.old.push(rest);
                    hunk.new.push(rest);
                }
                Some(("-", rest)) => hunk.old.push(rest),
                Some(("+", rest)) => hunk.new.push(rest),
                Some(("\\", _)) => {}
                // An empty context line some tools write without its space.
                None => {
                    hunk.old.push("");
                    hunk.new.push("");
                }
                _ => return Err(format!("a hunk line that is not context, - or +: {line}")),
            }
        }
        if hunk.old.len() != old_n || hunk.new.len() != new_n {
            return Err(format!(
                "a hunk whose lines do not match its header: {line}"
            ));
        }
        hunks.push(hunk);
    }
    if hunks.is_empty() {
        return Err("no hunk".to_string());
    }
    Ok(hunks)
}

/// `old` with `diff` applied, each hunk at exactly the line its header
/// names and its context and removed lines matching exactly.
fn patch(old: &str, diff: &str) -> Result<String, String> {
    let lines: Vec<&str> = old.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut at = 0;
    for hunk in hunks(diff)? {
        if hunk.start < at {
            return Err(format!(
                "a hunk at line {} overlaps the one before",
                hunk.start + 1
            ));
        }
        let end = hunk.start + hunk.old.len();
        if end > lines.len() || lines[hunk.start..end] != hunk.old[..] {
            return Err(format!(
                "the charter does not have the hunk's lines at line {}",
                hunk.start + 1
            ));
        }
        out.extend(&lines[at..hunk.start]);
        out.extend(&hunk.new);
        at = end;
    }
    out.extend(&lines[at..]);
    let mut text = out.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    Ok(text)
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
    fn the_may_decide_section_runs_to_the_next_heading() {
        assert_eq!(may_decide(CHARTER), Some(vec!["", "- Merges.", ""]));
        let nested = CHARTER.replace("- Merges.", "### Alone\n- Merges.");
        assert_eq!(may_decide(&nested).unwrap().len(), 4);
        assert_eq!(may_decide("# Flywheel\n"), None);
    }
}
