#!/usr/bin/env python3
"""Keep ticket event-table access and full-history fixtures at their named sites.

This is a source guard, not a Rust or SQL parser. Visibility is the primary
boundary; this catches common direct accesses and renamed imports in reviews.
The design's manifest is an exact-path list, with the reason for each entry.
"""

import re
import sys
from pathlib import Path

ROOTS = ("yard/src", "yard/store/src", "yard/values/src", "yard/tests", "yard/store/tests", "yard/harness/src", "yard/harness/tests", "app")
MANIFEST = Path("yard/docs/design/ticket-state.md")
PATTERNS = {
    # A different stream, such as session_events, is not the ticket table.
    "sql": re.compile(r"\b(?:from|join|update|into)\s+(?:\w+\s*\.\s*)?[\"`\[]?events\b", re.I),
    "history": re.compile(r"\b(?:store|self\s*\.\s*store)\s*\.\s*(?:events|history)\s*\(|\bself\s*\.\s*(?:events|history)\s*\(\s*(?:ticket|id)\s*\)|\bStore\s*::\s*(?:events|history|ticket_events_after)\b|\.\s*ticket_events_after\s*\("),
    "fixture": re.compile(r"\b(?:TicketEvents|FactsFold)\b|\bFacts\s*::\s*fold\s*\(|\buse\s+[^;]*(?:ticket_state|values\s*::\s*position|conductor\s*::\s*position)[^;]*\bfold\b|\b(?:use\s+[^;]*)?store\s*::\s*testing\s*::\s*(?:position\b|\*|\{[^;]*\bposition\b)", re.S),
}


def main():
    allowed = set()
    manifest = MANIFEST.read_text().split("<!-- ticket-history-allowlist -->", 1)[1].split("<!-- end-ticket-history-allowlist -->", 1)[0]
    for number, line in enumerate(manifest.splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        parts = line.split(" | ", 2)
        if len(parts) != 3 or parts[0] not in PATTERNS or not parts[2]:
            print(f"{MANIFEST}:{number}: invalid history allowance")
            return 1
        allowed.add((parts[0], parts[1]))
    bad = False
    for required in ROOTS[:3]:
        if not Path(required).is_dir():
            print(f"{required}: source directory is missing")
            bad = True
    for root in ROOTS:
        for path in sorted(p for p in Path(root).rglob("*") if p.suffix in (".rs", ".sql")):
            text = path.read_text()
            for kind, pattern in PATTERNS.items():
                if path.suffix == ".sql" and kind != "sql":
                    continue
                if (kind, path.as_posix()) in allowed:
                    continue
                match = pattern.search(text)
                if match:
                    line = text.count("\n", 0, match.start()) + 1
                    print(f"{path}:{line}: ticket {kind} access is not allowed")
                    bad = True
    return int(bad)


if __name__ == "__main__":
    sys.exit(main())
