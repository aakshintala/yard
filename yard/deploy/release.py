#!/usr/bin/env python3
"""Make and verify public release drafts from a green main push."""
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import subprocess
import sys
import tarfile
import tempfile
import zipfile

import checks_record

ROOT = Path(__file__).resolve().parents[2]
CLEAN_ENV = {'PATH': '/usr/bin:/bin:/usr/sbin:/sbin', 'HOME': '/'}


NOTE_PARTS = ('What changed for you', 'What you must do',
              "Whether the store's form changes", 'What does not work')


class Refusal(Exception):
    pass


def run(args, **kw):
    p = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, **kw)
    if p.returncode:
        # Do not forward diagnostics which might contain credentials.
        raise Refusal(f"{args[0]} failed")
    return p.stdout


def api(path, *args, data=None):
    return run(['gh', 'api', path, *args], input=data)


def obj(path, *args):
    return json.loads(api(path, *args))


def pages(path, key=None):
    result = obj(path, '--paginate', '--slurp')
    return [item for page in result for item in (page[key] if key else page)]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def tag_exists(repo, tag):
    from urllib.parse import quote
    refs = obj(f'repos/{repo}/git/matching-refs/tags/{quote(tag, safe="")}')
    return any(ref['ref'] == 'refs/tags/' + tag for ref in refs)


def releases(repo):
    return pages(f'repos/{repo}/releases?per_page=100')


def draft(repo, tag):
    found = [r for r in releases(repo) if r['tag_name'] == tag and r['draft']]
    if len(found) != 1:
        raise Refusal('expected exactly one draft with that tag')
    return found[0]


def assets(repo, release):
    return pages(f'repos/{repo}/releases/{release["id"]}/assets?per_page=100')


def asset_bytes(repo, asset):
    return api(f'repos/{repo}/releases/assets/{asset["id"]}', '-H', 'Accept: application/octet-stream')


def verified_files(repo, release):
    """The files its `SHA256SUMS` covers, and it, each read once and checked."""
    files = assets(repo, release)
    # checks.jsonl grows after the draft is made, so no sum covers it.
    files = [a for a in files if a['name'] != 'checks.jsonl' or
             sum(b['name'] == 'checks.jsonl' for b in files) > 1]
    names = [a['name'] for a in files]
    if len(names) != len(set(names)) or names.count('SHA256SUMS') != 1:
        raise Refusal('draft has duplicate files or no SHA256SUMS')
    sums = asset_bytes(repo, next(a for a in files if a['name'] == 'SHA256SUMS'))
    expected = {}
    for line in sums.decode('utf-8').splitlines():
        match = re.fullmatch(r'([0-9a-f]{64})  ([A-Za-z0-9._-]+)', line)
        if not match or match[2] in expected or match[2] == 'SHA256SUMS':
            raise Refusal('invalid SHA256SUMS')
        expected[match[2]] = match[1]
    if set(expected) != set(names) - {'SHA256SUMS'} or not expected:
        raise Refusal('draft files do not match SHA256SUMS')
    held = {'SHA256SUMS': sums}
    for a in files:
        if a['name'] != 'SHA256SUMS':
            held[a['name']] = asset_bytes(repo, a)
            if sha(held[a['name']]) != expected[a['name']]:
                raise Refusal('draft checksum differs: ' + a['name'])
    return held


def parse_tag(tag):
    """(number, candidate or None) of `vX.Y.Z` or `vX.Y.Z-rc.N`."""
    part = r'(?:0|[1-9][0-9]*)'
    match = re.fullmatch(rf'v({part}\.{part}\.{part})(?:-rc\.([1-9][0-9]*))?', tag)
    if not match:
        raise Refusal('invalid tag: use vX.Y.Z or vX.Y.Z-rc.N')
    return match[1], int(match[2]) if match[2] else None


def committed(commit, path):
    return run(['git', '-C', str(ROOT), 'show', f'{commit}:{path}']).decode('utf-8')


def check_data_steps(commit):
    """A release carries every step and preserves the last final list."""
    folder = 'yard/store/src/store/migrations/'
    path = folder + 'released.txt'
    text = committed(commit, path)
    lines = text.splitlines()
    names = {parts[1] for line in lines if line and not line.startswith('#')
             and len(parts := line.split()) >= 3}
    files = run(['git', '-C', str(ROOT), 'ls-tree', '-r', '--name-only', commit, '--', folder]).decode().splitlines()
    missing = [f for f in files if f.endswith('.sql') and 'migrations/' + f[len(folder):] not in names]
    if missing:
        raise Refusal('release list lacks data steps: ' + ', '.join(missing))
    if run(['git', '-C', str(ROOT), 'rev-parse', '--is-shallow-repository']).decode().strip() != 'false':
        raise Refusal('cannot read all final tags in a shallow repository')
    tags = run(['git', '-C', str(ROOT), 'tag', '--list']).decode().splitlines()
    finals = [t for t in tags if re.fullmatch(r'v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)', t)]
    if finals:
        latest = max(finals, key=lambda t: tuple(map(int, t[1:].split('.'))))
        try:
            old = committed(latest, path).splitlines()
        except Refusal:
            # Only historical final tags may predate the crate move.
            old = committed(latest, 'yard/src/store/migrations/released.txt').splitlines()
        it = iter(lines)
        if any(not any(line == previous for line in it) for previous in old):
            raise Refusal('release list lacks a line from ' + latest)


def check_number(commit, number):
    for path in ('yard/Cargo.toml', 'yard/harness/Cargo.toml', 'app/Cargo.toml'):
        package = re.search(r'^\[package\]\n(.*?)(?=^\[|\Z)', committed(commit, path), re.M | re.S)
        version = package and re.search(r'^version\s*=\s*"([^"]*)"', package[1], re.M)
        if not version or version[1] != number:
            raise Refusal(f'{path} does not have the number {number}')


def notes(commit, number):
    """The notes' text and its four parts, read at the commit."""
    path = f'yard/deploy/releases/{number}.md'
    try:
        text = committed(commit, path)
    except Refusal:
        raise Refusal('release notes are missing: ' + path) from None
    split = re.split(r'^## +(.+?) *$', text, flags=re.M)
    headings, bodies = split[1::2], split[2::2]
    if tuple(headings) != NOTE_PARTS or not all(b.strip() for b in bodies):
        raise Refusal(f'{path} needs these parts, in order, none empty: ' + '; '.join(NOTE_PARTS))
    return text, dict(zip(headings, bodies))


def newest(records, commit):
    """The newest line of each gate, and of each tool, for the commit."""
    found = {}
    for line in sorted((r for r in records if r['commit'] == commit), key=lambda r: r['date']):
        found[line['gate'], line.get('tool')] = line
    return found


def release_records(repo, release):
    return [line for a in assets(repo, release) if a['name'] == 'checks.jsonl'
            for line in checks_record.parse(asset_bytes(repo, a))]


def version_key(number):
    return tuple(int(n) for n in number.split('.'))


def last_passed(repo, number):
    """For each tool, the highest final release before `number` it passed in."""
    found = {}
    for release in releases(repo):
        match = re.fullmatch(r'v(\d+\.\d+\.\d+)', release['tag_name'])
        if release['draft'] or not match or version_key(match[1]) >= version_key(number):
            continue
        for (gate, tool), line in newest(release_records(repo, release), release['target_commitish']).items():
            if gate == 'tools' and line['result'] == 'passed':
                if tool not in found or version_key(match[1]) > version_key(found[tool]):
                    found[tool] = match[1]
    return found


def release_text(repo, commit, number, records):
    text, _ = notes(commit, number)
    lines = newest(records, commit)
    before = last_passed(repo, number)
    rows = ['| Tool | Version tested | Result | Last passed in |', '|---|---|---|---|']
    for tool in checks_record.TOOLS:
        line = lines.get(('tools', tool))
        result = line['result'] if line else 'not tested'
        tested = line['versions'].get(checks_record.TOOL_VERSIONS[tool]) if line else None
        last = number if result == 'passed' else before.get(tool, 'none')
        rows.append(f'| {tool} | {tested or "-"} | {result} | {last} |')
    return text.rstrip() + '\n\n' + '\n'.join(rows) + '\n'


def missing_gates(records, commit, number, parts, yes):
    """Everything that stops a final release, and the lines recording a yes."""
    lines = newest(records, commit)
    problems, said = [], []
    gates = ['suite', 'interview-ubuntu', 'interview-mac', 'update-ubuntu']
    if number == '1.0.0':
        gates += ['update-mac', 'round']
    for gate in gates:
        line = lines.get((gate, None))
        if not line:
            problems.append(f'{gate}: no line for this commit')
        elif line['result'] != 'passed':
            problems.append(f'{gate}: {line["result"]}')
    for tool in checks_record.TOOLS:
        line = lines.get(('tools', tool))
        if not line:
            problems.append(f'tools ({tool}): no line for this commit')
            continue
        result = line['result']
        if result == 'passed':
            continue
        if tool == 'Claude Code' or number == '1.0.0':
            problems.append(f'tools ({tool}): {result}')
        elif result == 'failed':
            if tool not in yes and 'owner' not in line:
                problems.append(f'tools ({tool}): failed, and no yes from the owner is recorded')
            elif tool not in parts['What does not work']:
                problems.append(f'tools ({tool}): failed, and is not named under "What does not work"')
            elif tool in yes:
                said.append(dict(line, date=checks_record.now(), owner=checks_record.OWNER_YES, post=yes[tool]))
    for line in said:
        checks_record.check(line)
    return problems, said


def last_candidate(repo, number, commit):
    """The published candidate a final release is made from."""
    found = {}
    for release in releases(repo):
        match = re.fullmatch(rf'v{re.escape(number)}-rc\.([1-9][0-9]*)', release['tag_name'])
        if match:
            found[int(match[1])] = release
    if not found:
        raise Refusal('no candidate of this number: make and publish one first')
    release = found[max(found)]
    if release['draft']:
        raise Refusal('the last candidate is still a draft: publish or discard it')
    if release['target_commitish'] != commit:
        raise Refusal('a final release goes on the commit of its last candidate')
    return release


def upload(repo, release, name, data):
    from urllib.parse import quote
    with tempfile.TemporaryDirectory() as td:
        path = Path(td) / name
        path.write_bytes(data)
        api(f'https://uploads.github.com/repos/{repo}/releases/{release["id"]}/assets?name={quote(name)}',
            '--method', 'POST', '-H', 'Content-Type: application/octet-stream', '--input', str(path))


def local_records(path):
    return checks_record.parse(path.read_bytes()) if path.exists() else []


def unique(records):
    return list({checks_record.dump([r]): r for r in records}.values())


def build_files(repo, commit, run_id):
    """The archives of a candidate, from the green run's build files."""
    artifacts = pages(f'repos/{repo}/actions/runs/{run_id}/artifacts?per_page=100', 'artifacts')
    source = source_files(commit)
    outputs = {}
    systems = [('yard-release-linux', 'yard-linux-x86_64.tar.gz', ('Linux', 'x86_64')),
               ('yard-release-macos', 'yard-macos-arm64.tar.gz', ('Darwin', 'arm64')),
               ('yard-release-linux-arm64', 'yard-linux-aarch64.tar.gz', ('Linux', 'aarch64'))]
    for artifact_name, output_name, host in systems:
        matches = [a for a in artifacts if a['name'] == artifact_name]
        if not matches and artifact_name == 'yard-release-linux-arm64':
            print('Linux ARM build is not available; leaving it out.')
            continue
        if len(matches) != 1 or matches[0]['expired']:
            raise Refusal('build file missing or expired: ' + artifact_name)
        artifact = matches[0]
        data = api(f'repos/{repo}/actions/artifacts/{artifact["id"]}/zip')
        if artifact.get('digest') != 'sha256:' + sha(data):
            raise Refusal('build digest differs: ' + artifact_name)
        files = unpack_build(data)
        if (platform.system(), platform.machine()) == host:
            with tempfile.TemporaryDirectory() as td:
                for binary in ('yard', 'yardd'):
                    path = Path(td) / binary
                    path.write_bytes(files[binary]); path.chmod(0o755)
                    if commit[:12] not in run([str(path), '--version'], env=CLEAN_ENV, cwd='/', stdin=subprocess.DEVNULL, timeout=300).decode():
                        raise Refusal(binary + ' reports a different commit')
        files.update(source)
        outputs[output_name] = archive(files)
    # The setup ticket defines how the installer is filled in. Do not ship a
    # template that cannot yet be tied to its release.
    if 'deploy/setup/install.sh' in source:
        raise Refusal('installer template needs the setup ticket\'s substitution contract')
    print('No install.sh in this release; setup is not built yet.')
    outputs['SHA256SUMS'] = ''.join(f'{sha(data)}  {name}\n' for name, data in sorted(outputs.items())).encode()
    return outputs


def unpack_build(data):
    result = {}
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        for entry in z.infolist():
            name = entry.filename
            if entry.is_dir():
                continue
            if not (name in ('yard', 'yardd') or re.fullmatch(r'briefs/[^/]+\.md', name)) or name in result:
                raise Refusal('unexpected build file: ' + name)
            result[name] = z.read(entry)
    if not {'yard', 'yardd'} <= result.keys() or not any(x.startswith('briefs/') for x in result):
        raise Refusal('build file is incomplete')
    return result


def source_files(commit):
    paths = ['yard/deploy/systemd', 'yard/deploy/launchd', 'yard/deploy/yard-update.py',
             'yard/deploy/INSTALL.md',
             'yard/deploy/install-update-helper.sh', 'yard/deploy/macos', 'yard/deploy/starter', 'yard/deploy/setup']
    names = run(['git', '-C', str(ROOT), 'ls-tree', '-r', '--name-only', commit, '--', *paths]).decode().splitlines()
    return {n.removeprefix('yard/'): run(['git', '-C', str(ROOT), 'show', f'{commit}:{n}']) for n in names}


def archive(files):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode='w:gz') as tar:
        for name, data in sorted(files.items()):
            entry = tarfile.TarInfo(name)
            entry.size = len(data)
            entry.mode = 0o755 if name in ('yard', 'yardd') or name.endswith(('.sh', '.py')) else 0o644
            tar.addfile(entry, io.BytesIO(data))
    return out.getvalue()


def mac_verdict(runs):
    """scripts/mac_check.py's `verdict`."""
    newest = {}
    for run in runs:
        if run['name'] == 'check-macos' and run['conclusion'] != 'skipped':
            suite = run['check_suite']['id']
            if suite not in newest or run['id'] > newest[suite]['id']:
                newest[suite] = run
    ended = [run['conclusion'] for run in newest.values()]
    if any(end not in (None, 'success', 'neutral') for end in ended):
        return False
    return True if 'success' in ended else None


def make(repo, commit, tag, record_file):
    number, candidate = parse_tag(tag)
    commit = run(['git', '-C', str(ROOT), 'rev-parse', '--verify', commit + '^{commit}']).decode().strip()
    comparison = obj(f'repos/{repo}/compare/{commit}...main')
    if comparison['status'] not in ('ahead', 'identical'):
        raise Refusal('commit is not on main')
    if tag_exists(repo, tag) or any(r['tag_name'] == tag for r in releases(repo)):
        raise Refusal('tag or release already exists')
    check_number(commit, number)
    notes(commit, number)
    check_data_steps(commit)
    records = local_records(record_file)
    runs = pages(f'repos/{repo}/actions/runs?event=push&branch=main&head_sha={commit}&per_page=100', 'workflow_runs')
    if not runs or not all(r['head_sha'] == commit and r['event'] == 'push' and r['head_branch'] == 'main' and r['status'] == 'completed' and r['conclusion'] == 'success' for r in runs):
        raise Refusal('push runs on main are not green')
    full = [r for r in runs if r['name'] == 'yard' and r['path'] == '.github/workflows/yard.yml']
    if not full:
        raise Refusal('no green yard push run on main')
    check_runs = pages(f'repos/{repo}/commits/{commit}/check-runs?filter=latest&per_page=100', 'check_runs')
    statuses = pages(f'repos/{repo}/commits/{commit}/status?per_page=100', 'statuses')
    # check-macos is judged over every run: a later one that skipped the tests
    # must not hide its verdict.
    mac = mac_verdict(pages(f'repos/{repo}/commits/{commit}/check-runs?check_name=check-macos&filter=all&per_page=100', 'check_runs'))
    if not (check_runs or statuses) or not all(c['status'] == 'completed' and c['conclusion'] in ('success', 'neutral', 'skipped') for c in check_runs if c.get('name') != 'check-macos') or not all(s['state'] == 'success' for s in statuses):
        raise Refusal('commit checks are not green')
    # The release holds Mac binaries, so a Mac must have tested the commit.
    if mac is not True:
        raise Refusal('check-macos has not passed on this commit: `gh workflow run yard-macos.yml --ref main` starts it on main\'s newest commit')
    selected = max(full, key=lambda r: r['id'])
    workflow = obj(f'repos/{repo}/actions/workflows/{selected["workflow_id"]}')
    if workflow['name'] != 'yard' or workflow['path'] != '.github/workflows/yard.yml':
        raise Refusal('wrong yard workflow')
    if candidate:
        outputs = build_files(repo, commit, selected['id'])
    else:
        source = last_candidate(repo, number, commit)
        outputs = verified_files(repo, source)
        records += release_records(repo, source)
    # Recheck the mutable remote immediately before creating a draft.
    if tag_exists(repo, tag) or any(r['tag_name'] == tag for r in releases(repo)):
        raise Refusal('tag or release already exists')
    suite = {'commit': commit, 'gate': 'suite', 'result': 'passed', 'date': checks_record.now(), 'versions': {}}
    records = unique(records + [suite])
    body = json.dumps({'tag_name': tag, 'target_commitish': commit, 'draft': True, 'prerelease': bool(candidate),
                       'body': release_text(repo, commit, number, records)}).encode()
    write_records(record_file, records)
    release = json.loads(api(f'repos/{repo}/releases', '--method', 'POST', '--input', '-', data=body))
    # SHA256SUMS goes after the files it names: an interrupted upload cannot publish.
    for name in sorted(outputs, key=lambda n: n == 'SHA256SUMS'):
        upload(repo, release, name, outputs[name])
    upload(repo, release, 'checks.jsonl', checks_record.dump([r for r in records if r['commit'] == commit]))
    print('Draft created:', tag)


def write_records(path, records):
    """Add to the local file the lines it does not hold."""
    held = {checks_record.dump([r]) for r in local_records(path)}
    with path.open('ab') as out:
        out.write(checks_record.dump([r for r in records if checks_record.dump([r]) not in held]))


def publish(repo, tag, checks, yes):
    r = draft(repo, tag)
    drafted = verified_files(repo, r)
    if tag_exists(repo, tag):
        raise Refusal('tag already exists')
    number, candidate = parse_tag(tag)
    commit = r['target_commitish']
    records = unique(release_records(repo, r) + local_records(checks))
    if candidate:
        if newest(records, commit).get(('suite', None), {}).get('result') != 'passed':
            raise Refusal('missing: suite has no passed line for this commit')
    else:
        source = last_candidate(repo, number, commit)
        if drafted != verified_files(repo, source):
            raise Refusal('the draft is not the last candidate\'s files: discard it and make it again')
        problems, said = missing_gates(records, commit, number, notes(commit, number)[1], yes)
        if problems:
            raise Refusal('missing:\n  ' + '\n  '.join(problems))
        records += said
    text = release_text(repo, commit, number, records)
    # Kept on disk first, so a failed upload loses no line.
    write_records(checks, records)
    for a in assets(repo, r):
        if a['name'] == 'checks.jsonl':
            api(f'repos/{repo}/releases/assets/{a["id"]}', '--method', 'DELETE')
    upload(repo, r, 'checks.jsonl', checks_record.dump([x for x in records if x['commit'] == commit]))
    body = json.dumps({'draft': False, 'prerelease': bool(candidate), 'body': text}).encode()
    api(f'repos/{repo}/releases/{r["id"]}', '--method', 'PATCH', '--input', '-', data=body)
    print('Published:', tag)


def main():
    usage = ('usage: release.sh [--checks <file>] <commit> <tag> | --publish <tag> '
             '[--owner-yes "<tool>=<post>"]... | --discard <tag>')
    args, checks, yes = [], Path('checks.jsonl'), {}
    rest = iter(sys.argv[1:])
    for arg in rest:
        if arg == '--checks':
            checks = Path(next(rest, ''))
        elif arg == '--owner-yes':
            tool, _, post = next(rest, '').partition('=')
            if tool not in checks_record.TOOLS or not re.fullmatch(r'P-[0-9]+', post):
                raise Refusal(usage)
            yes[tool] = post
        else:
            args.append(arg)
    if len(args) != 2 or (yes and args[0] != '--publish'):
        raise Refusal(usage)
    repo = json.loads(run(['gh', 'repo', 'view', '--json', 'nameWithOwner']))['nameWithOwner']
    if args[0] == '--publish':
        publish(repo, args[1], checks, yes)
    elif args[0] == '--discard':
        r = draft(repo, args[1])
        api(f'repos/{repo}/releases/{r["id"]}', '--method', 'DELETE')
        print('Discarded draft:', args[1])
    else:
        make(repo, *args, checks)


if __name__ == '__main__':
    try:
        main()
    except (Refusal, OSError, ValueError, KeyError, zipfile.BadZipFile, subprocess.TimeoutExpired) as e:
        print('release refused:', e, file=sys.stderr)
        sys.exit(1)
