#!/usr/bin/env python3
"""The format of `checks.jsonl`, one line per release check (setup.md section 1).

Edit this only to change that format. Scripts that run a check call `add_line`.
The file is attached to a public release, so no field can hold free text that
might name a machine, account or person.
"""
import datetime
import json
import re

# Each tool, and the key of its own version in `versions`.
TOOL_VERSIONS = {'Claude Code': 'claude', 'Codex': 'codex', 'Fiber': 'fiber', 'Pi': 'pi',
                 'Grok Build': 'grok', 'Antigravity': 'antigravity'}
TOOLS = tuple(TOOL_VERSIONS)
GATES = ('suite', 'interview-ubuntu', 'interview-mac', 'update-ubuntu', 'update-mac', 'tools', 'round')
RESULTS = ('passed', 'failed', 'not tested')
VERSIONED = ('yard', 'ubuntu', 'macos', *TOOL_VERSIONS.values())
OWNER_YES = 'owner said yes'


def check(line):
    """Raise ValueError unless `line` is a record in the format."""
    if not isinstance(line, dict):
        raise ValueError('a check record is not an object')
    needed = {'commit', 'gate', 'result', 'date', 'versions'}
    if line.get('gate') == 'tools':
        needed.add('tool')
    if 'owner' in line or 'post' in line:
        needed |= {'owner', 'post'}
    if set(line) != needed:
        raise ValueError('a check record has a missing or extra field')

    def matches(value, pattern):
        return isinstance(value, str) and re.fullmatch(pattern, value)

    versions = line['versions']
    if not (matches(line['commit'], r'[0-9a-f]{40}')
            and line['gate'] in GATES and line['result'] in RESULTS
            and matches(line['date'], r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ')
            and isinstance(versions, dict)
            and all(k in VERSIONED and matches(v, r'[0-9][0-9A-Za-z.+-]{0,63}') for k, v in versions.items())
            and ('tool' not in line or line['tool'] in TOOLS)
            and ('owner' not in line or (line['gate'] == 'tools' and line['owner'] == OWNER_YES
                                         and matches(line['post'], r'P-[0-9]+')))):
        raise ValueError('a check record has a field outside the format')


def parse(data):
    """The records in the bytes of a `checks.jsonl`, each one checked."""
    lines = [json.loads(text) for text in data.decode('utf-8').splitlines() if text.strip()]
    for line in lines:
        check(line)
    return lines


def dump(lines):
    return ''.join(json.dumps(line, sort_keys=True) + '\n' for line in lines).encode()


def now():
    return datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')


def add_line(path, commit, gate, result, versions, tool=None):
    """Append one record, dated now, to the file at `path`."""
    line = {'commit': commit, 'gate': gate, 'result': result, 'date': now(), 'versions': versions}
    if tool is not None:
        line['tool'] = tool
    check(line)
    with open(path, 'ab') as out:
        out.write(dump([line]))
    return line
