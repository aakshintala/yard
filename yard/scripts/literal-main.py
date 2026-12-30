#!/usr/bin/env python3
"""Reject literal base branches in this checkout's production Rust source.

The scan covers yard/src and yard/values/src. Each exception names a file under
yard/src and a line fragment and explains why it is not a repository's base
branch. New occurrences must read the configured branch or be added here with
a reason. This preserves the old base_branch test's scan.
"""

SCANNED = ("yard/src", "yard/values/src")

import os
import sys
from pathlib import Path

ALLOWED = (
    ("ports/git/live/plumbing.rs", 'main: "main".to_string()', "adapter default"),
    ("cli/live.rs", 'base_branch: "main".to_string()', "default without a repo"),
    ("worker/config.rs", 'base_branch: "main".to_string()', "order supplies branch"),
    ("service/workers.rs", 'base_branch: "main".to_string()', "unread on removal"),
    ("conductor/drive/steps.rs", 'start.payload["main"]', "event payload key"),
    ("store/search.rs", '*db != "main"', "SQLite database"),
    ("store/work.rs", 'context.database_name == Some("main")', "SQLite database"),
    ("store/work.rs", 'c"main",', "SQLite database"),
    ("store/tickets.rs", 'HOLD_MAIN: &str = "main"', "hold kind"),
    ("store/conditions.rs", '"main" |', "condition kind"),
    ("store/conditions.rs", '"main" =>', "condition kind"),
    ("store/factory.rs", '["github", "main", "release"', "condition kind"),
    ("config/routes.rs", '("main", &self.main)', "config key"),
    ("config/routes.rs", '"main" => return Some(of_repo(&self.main,', "config key"),
    ("service/console/activity.rs", 'yardd(change.at, "main"', "activity label"),
    ("service/console/activity.rs", '(HOLD_PASSED, "main", false)', "activity label"),
    ("store/commitments/trigger.rs", '(Some("main"), (Some("green")', "trigger word"),
)


def scan(src, shown):
    if not src.is_dir():
        raise FileNotFoundError(f"no source directory: {shown}")
    found = []
    for directory, dirs, files in os.walk(src, onerror=lambda error: (_ for _ in ()).throw(error)):
        dirs[:] = sorted(d for d in dirs if d not in ("tests", "testing"))
        for name in sorted(files):
            if not name.endswith(".rs") or name.endswith("tests.rs") or name == "testing.rs":
                continue
            path = Path(directory) / name
            relative = path.relative_to(src).as_posix()
            real = f"{shown}/{relative}"
            lines = path.read_text(encoding="utf-8").splitlines()
            for index, line in enumerate(lines):
                next_line = lines[index + 1].lstrip() if index + 1 < len(lines) else ""
                if line.strip() == "#[cfg(test)]" and "mod " in next_line:
                    break
                code = line.split("//", 1)[0]
                if '"main"' not in code or relative == "base_branch.rs":
                    continue
                if not any(f"yard/src/{file}" == real and text in code for file, text, _ in ALLOWED):
                    found.append(f"{real}:{index + 1}: {line.strip()}")
    return found


def main():
    try:
        found = []
        for shown in SCANNED:
            found += scan(Path(shown), shown)
    except (OSError, UnicodeError) as error:
        print(f"literal-main: {error}", file=sys.stderr)
        return 1
    for line in found:
        print(line)
    if found:
        print('literal-main: use the configured base branch instead of literal "main"')
    return int(bool(found))


if __name__ == "__main__":
    sys.exit(main())
