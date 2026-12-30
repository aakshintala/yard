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

ROOT = Path(__file__).resolve().parents[2]
CLEAN_ENV = {'PATH': '/usr/bin:/bin:/usr/sbin:/sbin', 'HOME': '/'}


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


def verify_draft(repo, release):
    files = assets(repo, release)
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
    for a in files:
        if a['name'] != 'SHA256SUMS' and sha(asset_bytes(repo, a)) != expected[a['name']]:
            raise Refusal('draft checksum differs: ' + a['name'])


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


def make(repo, commit, tag):
    if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]*', tag):
        raise Refusal('invalid tag')
    commit = run(['git', '-C', str(ROOT), 'rev-parse', '--verify', commit + '^{commit}']).decode().strip()
    comparison = obj(f'repos/{repo}/compare/{commit}...main')
    if comparison['status'] not in ('ahead', 'identical'):
        raise Refusal('commit is not on main')
    if tag_exists(repo, tag) or any(r['tag_name'] == tag for r in releases(repo)):
        raise Refusal('tag or release already exists')
    runs = pages(f'repos/{repo}/actions/runs?event=push&branch=main&head_sha={commit}&per_page=100', 'workflow_runs')
    if not runs or not all(r['head_sha'] == commit and r['event'] == 'push' and r['head_branch'] == 'main' and r['status'] == 'completed' and r['conclusion'] == 'success' for r in runs):
        raise Refusal('push runs on main are not green')
    full = [r for r in runs if r['name'] == 'yard' and r['path'] == '.github/workflows/yard.yml']
    if not full:
        raise Refusal('no green yard push run on main')
    checks = pages(f'repos/{repo}/commits/{commit}/check-runs?filter=latest&per_page=100', 'check_runs')
    statuses = pages(f'repos/{repo}/commits/{commit}/status?per_page=100', 'statuses')
    # check-macos is judged over every run: a later one that skipped the tests
    # must not hide its verdict.
    mac = mac_verdict(pages(f'repos/{repo}/commits/{commit}/check-runs?check_name=check-macos&filter=all&per_page=100', 'check_runs'))
    if not (checks or statuses) or not all(c['status'] == 'completed' and c['conclusion'] in ('success', 'neutral', 'skipped') for c in checks if c.get('name') != 'check-macos') or not all(s['state'] == 'success' for s in statuses):
        raise Refusal('commit checks are not green')
    # The release holds Mac binaries, so a Mac must have tested the commit.
    if mac is not True:
        raise Refusal('check-macos has not passed on this commit: `gh workflow run yard-macos.yml --ref main` starts it on main\'s newest commit')
    selected = max(full, key=lambda r: r['id'])
    workflow = obj(f'repos/{repo}/actions/workflows/{selected["workflow_id"]}')
    if workflow['name'] != 'yard' or workflow['path'] != '.github/workflows/yard.yml':
        raise Refusal('wrong yard workflow')
    run_id = selected['id']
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
    # Recheck the mutable remote immediately before creating a draft.
    if tag_exists(repo, tag) or any(r['tag_name'] == tag for r in releases(repo)):
        raise Refusal('tag or release already exists')
    body = json.dumps({'tag_name': tag, 'target_commitish': commit, 'draft': True}).encode()
    release = json.loads(api(f'repos/{repo}/releases', '--method', 'POST', '--input', '-', data=body))
    from urllib.parse import quote
    with tempfile.TemporaryDirectory() as td:
        for name, data in outputs.items():
            path = Path(td) / name
            path.write_bytes(data)
            api(f'https://uploads.github.com/repos/{repo}/releases/{release["id"]}/assets?name={quote(name)}',
                '--method', 'POST', '-H', 'Content-Type: application/octet-stream', '--input', str(path))
    print('Draft created:', tag)


def main():
    args = sys.argv[1:]
    if len(args) != 2:
        raise Refusal('usage: release.sh <commit> <tag> | --publish <tag> | --discard <tag>')
    repo = json.loads(run(['gh', 'repo', 'view', '--json', 'nameWithOwner']))['nameWithOwner']
    if args[0] == '--publish':
        r = draft(repo, args[1])
        verify_draft(repo, r)
        if tag_exists(repo, args[1]):
            raise Refusal('tag already exists')
        api(f'repos/{repo}/releases/{r["id"]}', '--method', 'PATCH', '--input', '-', data=b'{"draft":false}')
        print('Published:', args[1])
    elif args[0] == '--discard':
        r = draft(repo, args[1])
        api(f'repos/{repo}/releases/{r["id"]}', '--method', 'DELETE')
        print('Discarded draft:', args[1])
    else:
        make(repo, *args)


if __name__ == '__main__':
    try:
        main()
    except (Refusal, OSError, ValueError, KeyError, zipfile.BadZipFile, subprocess.TimeoutExpired) as e:
        print('release refused:', e, file=sys.stderr)
        sys.exit(1)
