#!/usr/bin/env python3
"""List and check released data steps and their fixtures.

Paths are relative to yard/store/src/store. A repair appends: version path sum
replaces=oldsum reason. Run `python3 yard/scripts/released-steps.py add X.Y.Z`
in the release-number PR, after the last squash before 1.0.
"""
import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
STORE = ROOT / 'yard/store/src/store'
MANIFEST = 'yard/store/src/store/migrations/released.txt'
VERSION = re.compile(r'(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\Z')
SUM = re.compile(r'[0-9a-f]{64}\Z')


def git(*args):
    return subprocess.run(['git', '-C', str(ROOT), *args], check=True, capture_output=True, text=True).stdout


def final_tag():
    if os.environ.get('CI') and git('rev-parse', '--is-shallow-repository').strip() != 'false':
        raise ValueError('cannot read all tags from a shallow repository')
    try:
        tags = git('tag', '--list').splitlines()
    except subprocess.CalledProcessError:
        if os.environ.get('CI'):
            raise
        print('tags unavailable; tag comparison skipped')
        return None
    finals = [t for t in tags if t.startswith('v') and VERSION.fullmatch(t[1:])]
    if not finals:
        print('no final tag; ' + ('nothing to compare' if os.environ.get('CI') else 'tag comparison skipped'))
        return None
    return max(finals, key=lambda t: tuple(map(int, t[1:].split('.'))))


def entries(text):
    previous = {}
    for line in text.splitlines():
        if not line.strip() or line.startswith('#'):
            continue
        parts = line.split(maxsplit=4)
        if len(parts) < 3 or not VERSION.fullmatch(parts[0]) or not SUM.fullmatch(parts[2]):
            raise ValueError('invalid manifest line: ' + line)
        name, checksum = parts[1:3]
        path = PurePosixPath(name)
        if str(path) != name or '..' in path.parts or path.is_absolute() or not (name.startswith('migrations/') and name.endswith('.sql') or name.startswith('testdata/releases/')):
            raise ValueError('invalid manifest path: ' + name)
        old = previous.get(name)
        if old and checksum != old:
            if len(parts) != 5 or parts[3] != 'replaces=' + old or not parts[4].strip():
                raise ValueError('changed checksum must name the previous checksum and reason: ' + name)
        elif len(parts) != 3:
            raise ValueError('unexpected repair on ' + name)
        previous[name] = checksum
    return previous


def check():
    text = (ROOT / MANIFEST).read_text()
    expected = entries(text)
    for name, checksum in expected.items():
        path = STORE / name
        if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != checksum:
            raise ValueError('missing or changed released file: ' + name)
    tag = final_tag()
    if tag:
        old = git('show', f'{tag}:{MANIFEST}').splitlines()
        current = text.splitlines()
        # Preserve duplicates as well as content and order.
        pos = 0
        for line in old:
            while pos < len(current) and current[pos] != line:
                pos += 1
            if pos == len(current):
                raise ValueError('line from ' + tag + ' is gone or edited: ' + line)
            pos += 1
    print('released data steps: OK')


def add(number):
    if not VERSION.fullmatch(number):
        raise ValueError('expected release number X.Y.Z')
    path = ROOT / MANIFEST
    text = path.read_text()
    existing = entries(text)
    files = sorted((STORE / 'migrations').glob('*.sql'))
    fixtures = STORE / 'testdata/releases'
    if fixtures.exists():
        files += sorted(p for p in fixtures.rglob('*') if p.is_file())
    lines = []
    for file in files:
        name = file.relative_to(STORE).as_posix()
        checksum = hashlib.sha256(file.read_bytes()).hexdigest()
        if name in existing and existing[name] != checksum:
            raise ValueError('repair ' + name + ' by appending a replacement and reason first')
        lines.append(f'{number} {name} {checksum}\n')
    with path.open('a') as out:
        if text and not text.endswith('\n'):
            out.write('\n')
        out.writelines(lines)


if __name__ == '__main__':
    try:
        if len(sys.argv) == 1 or sys.argv[1:] == ['check']:
            check()
        elif len(sys.argv) == 3 and sys.argv[1] == 'add':
            add(sys.argv[2])
        else:
            raise ValueError('usage: released-steps.py [check | add X.Y.Z]')
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print('released data steps: ' + str(error), file=sys.stderr)
        sys.exit(1)
