//! Reading git's diffs: changed lines, conflict markers, quoted paths,
//! and the remerge and blame helpers built on them.

use super::*;

/// The changes `diff -U0` shows: each line removed, with its number on the
/// old side, and each added, with its number on the new side.
#[derive(Default)]
pub(super) struct LineChanges {
    removed: Vec<(usize, String)>,
    added: Vec<(usize, String)>,
}

pub(super) fn line_changes(diff: &str) -> LineChanges {
    let mut changes = LineChanges::default();
    let (mut old, mut new) = (0, 0);
    let mut in_hunk = false;
    for line in diff.lines() {
        if let Some(header) = line.strip_prefix("@@ -") {
            // `@@ -old[,count] +new[,count] @@`
            let mut fields = header.split(' ');
            let start = |field: Option<&str>| -> usize {
                field
                    .and_then(|field| field.trim_start_matches('+').split(',').next())
                    .and_then(|number| number.parse().ok())
                    .unwrap_or(0)
            };
            old = start(fields.next());
            new = start(fields.next());
            in_hunk = true;
        } else if !in_hunk {
            continue;
        } else if let Some(text) = line.strip_prefix('-') {
            changes.removed.push((old, text.to_string()));
            old += 1;
        } else if let Some(text) = line.strip_prefix('+') {
            changes.added.push((new, text.to_string()));
            new += 1;
        }
    }
    changes
}

/// A conflict-marker line of `kind` (one of `<`, `=`, `>`), as git writes it
/// with `merge.conflictStyle=merge`, which yard pins for every merge and
/// remerge diff it runs: `<` and `>` are seven of the character, a space and
/// a non-empty label, which git always writes; `=` is seven and nothing
/// else. A bare `<<<<<<<` is the file's own. There is no `|` base marker: a
/// `|||||||` line is the file's own content too.
pub(super) fn marker(line: &str, kind: char) -> bool {
    let rest = line.trim_start_matches(kind);
    if line.len() - rest.len() != 7 {
        return false;
    }
    match kind {
        '=' => rest.is_empty(),
        _ => rest
            .strip_prefix(' ')
            .is_some_and(|label| !label.is_empty()),
    }
}

/// Where a removed line of a conflicted file stands among the conflict
/// regions git's own merge left in it: the markers are the removed lines
/// from `<<<<<<<` to `>>>>>>>`; a line that looks like one outside a region
/// is the file's own. A region has one separator: the first removed line of
/// exactly seven `=` in it. Later ones are the file's own text (a Markdown
/// rule), whichever side wrote them, and are counted.
#[derive(Default)]
pub(super) struct Markers {
    inside: bool,
    separated: bool,
}

impl Markers {
    /// Whether the removed `line` is a conflict marker.
    pub(super) fn removed(&mut self, line: &str) -> bool {
        match self.inside {
            false if marker(line, '<') => {
                self.inside = true;
                self.separated = false;
                true
            }
            true if marker(line, '>') => {
                self.inside = false;
                true
            }
            true if marker(line, '=') && !self.separated => {
                self.separated = true;
                true
            }
            _ => false,
        }
    }
}

/// The path of a `diff --git` header's `names` (what follows the keyword):
/// git quotes a path with non-ASCII characters, tabs, newlines, quotes or
/// backslashes in C style, each half separately. With no rename both halves
/// are the path.
pub(super) fn header_path(names: &str) -> Option<String> {
    if let Some(quoted) = names.strip_prefix('"') {
        let (path, _) = unquote(quoted)?;
        return Some(path.strip_prefix("a/")?.to_string());
    }
    let names = names.strip_prefix("a/")?;
    names
        .get(..names.len().saturating_sub(3) / 2)
        .map(str::to_string)
}

/// The text of a C-style quoted string whose opening quote is already
/// consumed, and what follows its closing quote.
pub(super) fn unquote(text: &str) -> Option<(String, &str)> {
    let mut bytes = Vec::new();
    let raw = text.as_bytes();
    let mut at = 0;
    while let Some(&byte) = raw.get(at) {
        at += 1;
        match byte {
            b'"' => {
                let path = String::from_utf8_lossy(&bytes).into_owned();
                return Some((path, text.get(at..)?));
            }
            b'\\' => {
                let escaped = *raw.get(at)?;
                at += 1;
                bytes.push(match escaped {
                    b'a' => 7,
                    b'b' => 8,
                    b'f' => 12,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 11,
                    b'0'..=b'3' => {
                        let digits = raw.get(at..at + 2)?;
                        at += 2;
                        let octal = [escaped, digits[0], digits[1]];
                        u8::from_str_radix(std::str::from_utf8(&octal).ok()?, 8).ok()?
                    }
                    other => other,
                });
            }
            other => bytes.push(other),
        }
    }
    None
}

/// How git starts a removed and an added line it marks as moved, under the
/// colours `LiveGit::moved_lines` sets: magenta and cyan.
const OLD_MOVED: &str = "\x1b[35m-";
const NEW_MOVED: &str = "\x1b[36m+";

/// The moved lines of each file in a coloured `git diff --color-moved`,
/// read from the colour each `-` and `+` line starts with. A file is named
/// by its `+++` path, or by its `---` path when deleted.
pub(super) fn moved_lines(diff: &str) -> Vec<MovedLines> {
    let mut files: Vec<MovedLines> = Vec::new();
    let mut old_path = None;
    let mut in_hunk = false;
    for line in diff.lines() {
        let plain = uncoloured(line);
        if plain.starts_with("diff --git ") {
            (in_hunk, old_path) = (false, None);
            continue;
        }
        if !in_hunk {
            if let Some(name) = plain.strip_prefix("--- ") {
                old_path = diff_name(name, "a/");
            } else if let Some(name) = plain.strip_prefix("+++ ") {
                let path = diff_name(name, "b/").or(old_path.take());
                files.push(MovedLines {
                    path: path.unwrap_or_default(),
                    removed: Vec::new(),
                    added: Vec::new(),
                });
            } else if plain.starts_with("@@") {
                in_hunk = true;
            }
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if line.starts_with(OLD_MOVED) {
            file.removed.push(moved_text(line));
        } else if line.starts_with(NEW_MOVED) {
            file.added.push(moved_text(line));
        }
    }
    files.retain(|file| !file.removed.is_empty() || !file.added.is_empty());
    files
}

/// The text of a coloured `-` or `+` line: no colour codes, no marker.
fn moved_text(line: &str) -> String {
    uncoloured(line).chars().skip(1).collect()
}

/// `line` with git's colour codes (`ESC [ ... m`) taken out.
fn uncoloured(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find("\x1b[") {
        plain.push_str(&rest[..at]);
        rest = &rest[at + 2..];
        match rest.find('m') {
            Some(end) => rest = &rest[end + 1..],
            None => rest = "",
        }
    }
    plain.push_str(rest);
    plain
}

/// The path a `---` or `+++` line names, less its `prefix`: `None` for
/// `/dev/null`. git ends a name holding a space with a tab, and quotes one
/// holding a quote, backslash or control character.
fn diff_name(name: &str, prefix: &str) -> Option<String> {
    let name = name.strip_suffix('\t').unwrap_or(name);
    if name == "/dev/null" {
        return None;
    }
    let name = match name.strip_prefix('"') {
        Some(quoted) => unquote(quoted)?.0,
        None => name.to_string(),
    };
    name.strip_prefix(prefix).map(str::to_string)
}

impl LiveGit {
    /// The files `git show --remerge-diff` shows for `commit`, with the lines
    /// it adds and removes against git's own merge, markers left out.
    pub(super) fn remerged(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
    ) -> Result<Vec<Remerged>, PortError> {
        // The conflict style the user set is no business of the measure: the
        // `diff3` base section is not a line the resolution dropped.
        let args = [
            "-c",
            "merge.conflictStyle=merge",
            "show",
            "--remerge-diff",
            "--format=",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            commit.0.as_str(),
        ];
        let shown = self.git(&worktree.path, &args)?;
        let mut files: Vec<Remerged> = Vec::new();
        let mut markers = Markers::default();
        let mut in_hunk = false;
        for line in shown.lines() {
            if let Some(names) = line.strip_prefix("diff --git ") {
                files.push(Remerged {
                    path: header_path(names).unwrap_or_else(|| names.to_string()),
                    ..Remerged::default()
                });
                markers = Markers::default();
                in_hunk = false;
                continue;
            }
            let Some(file) = files.last_mut() else {
                continue;
            };
            if !in_hunk {
                if line.starts_with("remerge CONFLICT") {
                    file.conflicted = true;
                }
                in_hunk = line.starts_with("@@ ");
            } else if line.starts_with("@@ ") {
                // A later hunk of the file: its markers are the same regions.
            } else if line.starts_with('+') {
                file.added += 1;
            } else if let Some(text) = line.strip_prefix('-') {
                let is_marker = file.conflicted && markers.removed(text);
                file.removed += u32::from(!is_marker);
            }
        }
        Ok(files)
    }

    /// Whether `file` is binary on either side of the merge of `ours` and
    /// `theirs`: `git diff --numstat` counts no lines in it.
    pub(super) fn binary(
        &self,
        worktree: &Worktree,
        ours: &CommitSha,
        theirs: &CommitSha,
        file: &str,
    ) -> Result<bool, PortError> {
        let spec = format!(":(literal){file}");
        let args = [
            "diff",
            "--numstat",
            "--no-renames",
            &ours.0,
            &theirs.0,
            "--",
            &spec,
        ];
        let numstat = self.git(&worktree.path, &args)?;
        Ok(numstat.lines().any(|line| line.starts_with("-\t-\t")))
    }

    /// [`Git::base_holds`]: the file at the merge-base of `commit`
    /// holds every quote, and the diff from that base to `commit` adds none
    /// of `lines`.
    pub(super) fn holds_at_base(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        path: &str,
        lines: &[u32],
        quotes: &[String],
    ) -> Result<bool, PortError> {
        // Main as it is now: a stale ref gives an old base, and main's
        // newer lines then read as the branch's.
        {
            let _clone = self.lock_clone_of(worktree)?;
            self.git(&worktree.path, &["fetch", "--quiet", REMOTE, &self.main])?;
        }
        let Some(base) = self.merge_base(worktree, commit)? else {
            return Ok(false);
        };
        let Some(text) = self.file_at(worktree, &base.0, path)? else {
            return Ok(false);
        };
        if !quotes.iter().all(|quote| text.contains(quote.trim())) {
            return Ok(false);
        }
        if lines.is_empty() {
            return Ok(true);
        }
        // A cited line the commit's copy does not have is no code the base
        // holds.
        let Some(head) = self.file_at(worktree, &commit.0, path)? else {
            return Ok(false);
        };
        let length = u32::try_from(head.lines().count()).unwrap_or(u32::MAX);
        if lines.iter().any(|at| *at == 0 || *at > length) {
            return Ok(false);
        }
        let changes = self.changes(worktree, &base.0, &commit.0, &git_path(path))?;
        Ok(!changes
            .added
            .iter()
            .any(|(at, _)| u32::try_from(*at).is_ok_and(|at| lines.contains(&at))))
    }

    /// `git diff -U0` of `file` from `from` to `to`.
    pub(super) fn changes(
        &self,
        worktree: &Worktree,
        from: &str,
        to: &str,
        file: &str,
    ) -> Result<LineChanges, PortError> {
        let spec = format!(":(literal){file}");
        let args = [
            "diff",
            "-U0",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            from,
            to,
            "--",
            &spec,
        ];
        Ok(line_changes(&self.git(&worktree.path, &args)?))
    }

    /// Each change of either side to `file` that the merge `commit` undid,
    /// from the file's versions at the merge base, each parent and the
    /// merge: a line a side added that the merge lacks is dropped; a line a
    /// side deleted that the merge holds is restored. A change of main's
    /// (`theirs`) is named by the subject of the main commit that made it.
    pub(super) fn undone(
        &self,
        worktree: &Worktree,
        commit: &CommitSha,
        ours: &CommitSha,
        theirs: &CommitSha,
        file: &str,
    ) -> Result<Vec<Undone>, PortError> {
        let path = &worktree.path;
        let base = self.git(path, &["merge-base", &ours.0, &theirs.0])?;
        let merged = self.changes(worktree, &base, &commit.0, file)?;
        let deleted: Vec<usize> = merged.removed.iter().map(|(at, _)| *at).collect();
        let mut undone = Vec::new();
        for (side, main) in [(ours, false), (theirs, true)] {
            let made = self.changes(worktree, &base, &side.0, file)?;
            let lost = self.changes(worktree, &side.0, &commit.0, file)?;
            let lost: Vec<usize> = lost.removed.iter().map(|(at, _)| *at).collect();
            let range = format!("{base}..{}", side.0);
            for (at, line) in &made.added {
                if !lost.contains(at) {
                    continue;
                }
                let main = match main {
                    true => Some(self.blamed(worktree, &range, *at, file)?),
                    false => None,
                };
                undone.push(Undone {
                    file: file.to_string(),
                    restored: false,
                    main,
                    line: line.clone(),
                });
            }
            for (at, line) in &made.removed {
                if deleted.contains(at) {
                    continue;
                }
                let main = match main {
                    true => Some(self.deleted_by(worktree, &base, &side.0, *at, file)?),
                    false => None,
                };
                undone.push(Undone {
                    file: file.to_string(),
                    restored: true,
                    main,
                    line: line.clone(),
                });
            }
        }
        Ok(undone)
    }

    /// The subject of the commit in `range` that wrote line `at` of `file`.
    pub(super) fn blamed(
        &self,
        worktree: &Worktree,
        range: &str,
        at: usize,
        file: &str,
    ) -> Result<String, PortError> {
        let lines = format!("{at},{at}");
        let args = ["blame", "--porcelain", "-L", &lines, range, "--", file];
        let blame = self.git(&worktree.path, &args)?;
        Ok(blame
            .lines()
            .find_map(|line| line.strip_prefix("summary "))
            .unwrap_or("a commit on main")
            .to_string())
    }

    /// The subject of the commit between `base` and `side` that deleted line
    /// `at` of `file`'s version at `base`: the first commit after the last
    /// one that still held that line, found by a reverse blame.
    pub(super) fn deleted_by(
        &self,
        worktree: &Worktree,
        base: &str,
        side: &str,
        at: usize,
        file: &str,
    ) -> Result<String, PortError> {
        let fallback = "a commit on main".to_string();
        let (path, range, lines) = (
            &worktree.path,
            format!("{base}..{side}"),
            format!("{at},{at}"),
        );
        let args = [
            "blame",
            "--reverse",
            "--porcelain",
            "-L",
            &lines,
            &range,
            "--",
            file,
        ];
        let blame = self.git(path, &args)?;
        let Some(last) = blame.split_whitespace().next() else {
            return Ok(fallback);
        };
        let after = format!("{last}..{side}");
        let args = [
            "rev-list",
            "--reverse",
            "--topo-order",
            "--ancestry-path",
            &after,
        ];
        let walked = self.git(path, &args)?;
        let Some(first) = walked.lines().next() else {
            return Ok(fallback);
        };
        let subject = self.git(path, &["show", "--no-patch", "--format=%s", first])?;
        Ok(subject.lines().next().map_or(fallback, str::to_string))
    }
}
