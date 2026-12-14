"""The bench's private-string scan (docs/design/bench.md, section 4; D-567-1).

Every suite file passes it before it is written. It matches home paths
(a user's directory under the Mac's or Linux's home root), host names ending
`.local`, email addresses, and every non-blank line of the optional patterns file
named by the environment variable `BENCH_PRIVATE_PATTERNS`, as a literal in any case. That file holds private
names, so it lives outside the repo and is never committed. A match is reported by
its class only, never by the string it matched. Standard library only.
"""
import os
import re

ENV = "BENCH_PRIVATE_PATTERNS"
CLASSES = (
    ("home path", re.compile(r"/(?:Users|home)/[^/\s]+/")),
    ("host", re.compile(r"\b[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.local\b", re.I)),
    ("email", re.compile(r"[\w.+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+")),
)


class PatternsFault(Exception):
    """The patterns file is named but cannot be read."""


def listed(environ=None):
    """The patterns file's lines, or none when the variable is unset or empty."""
    path = (environ if environ is not None else os.environ).get(ENV, "")
    if not path:
        return []
    try:
        with open(path) as f:
            return [line.strip() for line in f if line.strip()]
    except OSError as e:
        raise PatternsFault("%s names a file that cannot be read: %s" % (ENV, e.strerror))


def classes(text, patterns):
    """The classes of private string `text` holds, in CLASSES order then `listed`."""
    found = [name for name, rx in CLASSES if rx.search(text)]
    low = text.lower()
    if any(p.lower() in low for p in patterns):
        found.append("listed")
    return found
