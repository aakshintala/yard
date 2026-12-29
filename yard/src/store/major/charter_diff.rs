//! The unified diff of a charter edit (`docs/design/roles.md`, section 1):
//! what makes a decision's body a diff, and the text it makes of a charter.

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
    // The closing `@@`: a line that only starts like a header is no header.
    (words.next()? == "@@").then_some((start, old, new))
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
        if hunk.ops.is_empty() {
            return Err(format!("a hunk with no lines: {line}"));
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
pub(crate) fn patch(old: &str, diff: &str) -> Result<String, String> {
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

/// A header line's path: the part before a tab, without the `a/` or `b/` a
/// diff puts before it.
fn path_of(line: &str) -> &str {
    let path = line.split('\t').next().unwrap_or_default().trim();
    path.strip_prefix("b/")
        .or_else(|| path.strip_prefix("a/"))
        .unwrap_or(path)
}

/// The file `body` is a unified diff of, when it is one: a `---` line and the
/// `+++` line right after it naming the same file, and hunks whose lines
/// match their headers. A body that only carries the markers, or whose two
/// headers name two files, is not one.
pub(super) fn target(body: &str) -> Option<&str> {
    let path = body
        .lines()
        .zip(body.lines().skip(1))
        .find_map(|(old, new)| {
            let (old, new) = (
                path_of(old.strip_prefix("--- ")?),
                path_of(new.strip_prefix("+++ ")?),
            );
            (old == new && !new.is_empty() && new != "/dev/null").then_some(new)
        })?;
    hunks(body).is_ok().then_some(path)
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
    fn a_hunk_start_that_overflows_is_refused_not_a_panic() {
        let diff = "--- a/c.md\n+++ b/c.md\n@@ -18446744073709551615,2 +1,2 @@\n a\n b\n";
        assert!(patch("a\nb\n", diff).is_err());
    }

    #[test]
    fn only_a_headed_diff_with_a_parsing_hunk_is_a_diff() {
        let diff = "--- a/c.md\n+++ b/c.md\n@@ -1,1 +1,2 @@\n a\n+x\n";
        assert_eq!(target(diff), Some("c.md"));
        assert_eq!(target(&format!("Read at: none.\n{diff}")), Some("c.md"));
        // The markers alone, as a general decision could carry them.
        assert!(target("Raise the budget.\n+++ roles.d/c.md\n@@ not a diff\n").is_none());
        // A hunk with no `---` line before its `+++` line.
        assert!(target("+++ b/c.md\n@@ -1,1 +1,2 @@\n a\n+x\n").is_none());
        // A `---` line naming another file than the `+++` line.
        assert!(target("--- a/other.md\n+++ b/c.md\n@@ -1,1 +1,2 @@\n a\n+x\n").is_none());
        // A header with no hunk.
        assert!(target("--- a/c.md\n+++ b/c.md\n").is_none());
        // A hunk header with no closing `@@`, or a hunk with no lines.
        let head = "--- a/c.md\n+++ b/c.md\n";
        for hunk in [
            "@@\n",
            "@@ -1,0 +1,0\n",
            "@@ -1,0 +1,0 @@\n",
            "@@ -1,1 +1,2\n a\n+x\n",
        ] {
            assert!(target(&format!("{head}{hunk}")).is_none(), "{hunk}");
        }
    }
}
