import hashlib
import io
import json
import os
import shutil
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[2]
FAKE = r'''#!/usr/bin/env python3
import json, os, pathlib, sys
from urllib.parse import urlparse, parse_qs, unquote
s = pathlib.Path(os.environ['FAKE_STATE'])
d = json.loads(s.read_text())
a = sys.argv[1:]
if any(os.environ['GH_TOKEN'] in arg for arg in a):
 print('credential passed in argv', file=sys.stderr); sys.exit(1)
if a[:2] == ['repo', 'view']:
 print(json.dumps({'nameWithOwner':'owner/repo'})); sys.exit()
p = a[1]; method = a[a.index('--method')+1] if '--method' in a else 'GET'
def ident(): return int(p.split('?')[0].split('/')[-1])
if method == 'POST' and p.endswith('/releases'):
 body = json.load(sys.stdin); d['made'] += 1
 d['releases'].append(dict(body, id=d['made'])); out=d['releases'][-1]
elif method == 'POST' and 'uploads.github.com' in p:
 name=parse_qs(urlparse(p).query)['name'][0]; data=pathlib.Path(a[a.index('--input')+1]).read_bytes().hex()
 d['next']+=1; d['assets'].append({'id':d['next'], 'release':int(p.split('/releases/')[1].split('/')[0]), 'name':name, 'data':data}); out={}
elif method == 'PATCH':
 next(r for r in d['releases'] if r['id']==ident()).update(json.load(sys.stdin)); out={}
elif method == 'DELETE' and '/releases/assets/' in p:
 d['assets']=[x for x in d['assets'] if x['id']!=ident()]; out={}
elif method == 'DELETE':
 d['releases']=[r for r in d['releases'] if r['id']!=ident()]; d['assets']=[x for x in d['assets'] if x['release']!=ident()]; out={}
elif '/git/matching-refs/' in p: out=[{'ref':'refs/tags/'+unquote(p.split('/tags/')[1])}] if d['tag'] else []
elif '/compare/' in p: out={'status':d['compare']}
elif '/actions/workflows/' in p: out={'name':'yard','path':'.github/workflows/yard.yml'}
elif '/check-runs?' in p: out=[{'check_runs':d['checks']}]
elif '/status?' in p: out=[{'statuses':d['statuses']}]
elif '/actions/runs?' in p: out=[{'workflow_runs':d['runs']}]
elif '/actions/runs/' in p: out=[{'artifacts':d['artifacts']}]
elif '/actions/artifacts/' in p:
 sys.stdout.buffer.write(bytes.fromhex(d['builds'][p.split('/')[-2]])); sys.exit()
elif '/releases/assets/' in p:
 x=next(x for x in d['assets'] if x['id']==ident()); sys.stdout.buffer.write(bytes.fromhex(x['data']))
 if 'then' in x: x['data']=x.pop('then'); s.write_text(json.dumps(d))
 sys.exit()
elif '/assets?' in p: out=[[x for x in d['assets'] if x['release']==int(p.split('/releases/')[1].split('/')[0])]]
elif '/releases?' in p: out=[d['releases']]
else: raise Exception(a)
s.write_text(json.dumps(d)); print(json.dumps(out))
'''


CANDIDATE, FINAL = 'v0.1.0-rc.1', 'v0.1.0'
PARTS = ('What changed for you', 'What you must do', "Whether the store's form changes", 'What does not work')


def git(repo, *args):
    return subprocess.check_output(['git', '-C', str(repo), '-c', 'user.name=t', '-c', 'user.email=t@invalid', *args], text=True).strip()


def notes(parts=PARTS):
    return ''.join(f'## {part}\n\n{"Codex may fail." if part == PARTS[3] else "Nothing."}\n\n' for part in parts)


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.dir = Path(self.temp.name)
        gh = self.dir / 'gh'; gh.write_text(FAKE); gh.chmod(0o755)
        self.state = self.dir / 'state'
        self.records = self.dir / 'checks.jsonl'
        # A repository of its own, holding the working copy of the producer.
        self.repo = self.dir / 'repo'
        shutil.copytree(ROOT / 'yard/deploy', self.repo / 'yard/deploy', ignore=shutil.ignore_patterns('__pycache__', 'releases'))
        migrations = self.repo / 'yard/store/src/store/migrations'
        migrations.mkdir(parents=True)
        (migrations / 'released.txt').write_text('# released steps\n')
        git(self.dir, 'init', '--quiet', str(self.repo))
        self.script = self.repo / 'yard/deploy/release.sh'
        self.commit = self.commit_release('0.1.0')
        self.fresh()

    def commit_release(self, number, versions=None, text=None):
        for path, version in zip(('yard/Cargo.toml', 'yard/harness/Cargo.toml', 'app/Cargo.toml'), versions or (number,) * 3):
            (self.repo / path).parent.mkdir(parents=True, exist_ok=True)
            (self.repo / path).write_text(f'[package]\nname = "x"\nversion = "{version}"\n')
        path = self.repo / f'yard/deploy/releases/{number}.md'
        path.parent.mkdir(exist_ok=True)
        path.unlink(missing_ok=True)
        if text != '':
            path.write_text(text or notes())
        git(self.repo, 'add', '-A')
        git(self.repo, 'commit', '--quiet', '--allow-empty', '-m', 'release')
        return git(self.repo, 'rev-parse', 'HEAD')

    def fresh(self):
        self.records.unlink(missing_ok=True)
        builds = {}; artifacts = []
        for i, name in enumerate(('yard-release-linux', 'yard-release-macos'), 1):
            stream = io.BytesIO()
            with zipfile.ZipFile(stream, 'w') as z:
                for binary in ('yard', 'yardd'):
                    z.writestr(binary, '#!/bin/sh\n[ -z "$GH_TOKEN$YARD_TOKEN$YARD_TOKEN_FILE$SENTINEL_SECRET" ] || exit 42\necho ' + self.commit[:12] + '\n')
                z.writestr('briefs/test.md', 'brief from CI')
            data = stream.getvalue(); builds[str(i)] = data.hex()
            artifacts.append({'id':i, 'name':name, 'expired':False, 'digest':'sha256:'+hashlib.sha256(data).hexdigest()})
        self.save({'builds':builds, 'artifacts':artifacts, 'releases':[], 'assets':[], 'made':0, 'next':100, 'tag':False, 'compare':'ahead', 'runs':[{'id':7,'workflow_id':4,'name':'yard','path':'.github/workflows/yard.yml','head_sha':self.commit,'event':'push','head_branch':'main','status':'completed','conclusion':'success'}], 'checks':[{'name':'check-macos','status':'completed','conclusion':'success','id':1,'check_suite':{'id':1}}], 'statuses':[{'state':'success'}]})

    def save(self, state): self.state.write_text(json.dumps(state))
    def load(self): return json.loads(self.state.read_text())
    def invoke(self, *args):
        token = 'sentinel-secret-never-print-or-pass'
        env = dict(os.environ, PATH=str(self.dir)+os.pathsep+os.environ['PATH'], FAKE_STATE=str(self.state), GH_TOKEN=token, YARD_TOKEN=token, YARD_TOKEN_FILE=token, SENTINEL_SECRET=token, PYTHONDONTWRITEBYTECODE='1')
        result = subprocess.run(['sh', str(self.script), *args], cwd=self.dir, env=env, capture_output=True, text=True)
        self.assertNotIn(token, result.stdout)
        self.assertNotIn(token, result.stderr)
        return result
    def ok(self, *args):
        result = self.invoke(*args); self.assertEqual(result.returncode, 0, result.stderr)
    def refused(self, because, *args):
        before = self.load()
        result = self.invoke(*args)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(because, result.stderr)
        self.assertEqual(self.load(), before)
    def create(self, tag=CANDIDATE): return self.invoke(self.commit, tag)
    def files(self, ident):
        return {a['name']: a['data'] for a in self.load()['assets'] if a['release'] == ident and a['name'] != 'checks.jsonl'}

    def final_draft(self, number='0.1.0'):
        self.fresh()
        self.ok(self.commit, f'v{number}-rc.1')
        self.ok('--publish', f'v{number}-rc.1')
        self.ok(self.commit, f'v{number}')

    def line(self, gate, result='passed', tool=None, commit=None, **extra):
        line = {'commit': commit or self.commit, 'gate': gate, 'result': result, 'date': '2999-01-01T00:00:00Z', 'versions': {}, **extra}
        if tool: line['tool'] = tool
        return line

    def passing(self):
        gates = ('interview-ubuntu', 'interview-mac', 'update-ubuntu', 'update-mac', 'round')
        tools = ('Claude Code', 'Codex', 'Fiber', 'Pi', 'Grok Build', 'Antigravity')
        return [self.line(g) for g in gates] + [self.line('tools', tool=t) for t in tools]

    def write(self, lines): self.records.write_text(''.join(json.dumps(x) + '\n' for x in lines))

    def test_refusals_make_nothing(self):
        original = self.load()
        for mode in ('red', 'other-red', 'queued', 'failed-check', 'pending-check', 'bad-status', 'no-checks', 'no-mac', 'no-yard', 'off-main', 'expired', 'digest', 'tag'):
            with self.subTest(mode=mode):
                d = json.loads(json.dumps(original))
                if mode == 'red': d['runs'][0]['conclusion'] = 'failure'
                if mode == 'other-red': d['runs'].append(dict(d['runs'][0], id=8, name='app', path='.github/workflows/app.yml', conclusion='failure'))
                if mode == 'queued': d['runs'].append(dict(d['runs'][0], id=8, status='queued', conclusion=None))
                if mode == 'failed-check': d['checks'][0]['conclusion'] = 'failure'
                if mode == 'pending-check': d['checks'][0].update(status='in_progress', conclusion=None)
                if mode == 'bad-status': d['statuses'][0]['state'] = 'failure'
                if mode == 'no-checks': d['checks'] = []; d['statuses'] = []
                if mode == 'no-mac': d['checks'][0]['name'] = 'check'
                if mode == 'no-yard': d['runs'][0]['name'] = 'app'
                if mode == 'off-main': d['compare'] = 'diverged'
                if mode == 'expired': d['artifacts'][0]['expired'] = True
                if mode == 'digest': d['artifacts'][0]['digest'] = 'sha256:bad'
                if mode == 'tag': d['tag'] = True
                self.save(d); p = self.create()
                self.assertNotEqual(p.returncode, 0, p.stderr)
                self.assertEqual(self.load()['made'], 0)

    def test_number_and_notes_are_required(self):
        self.refused('does not have the number', self.commit, 'v0.2.0')
        for versions in (('0.1.0', '0.2.0', '0.1.0'), ('0.1.0', '0.1.0', '0.2.0')):
            self.refused('does not have the number', self.commit_release('0.1.0', versions), CANDIDATE)
        self.refused('notes are missing', self.commit_release('0.1.0', text=''), CANDIDATE)
        for text in (notes(PARTS[:3]), notes(PARTS[1::-1] + PARTS[2:]), notes().replace('Nothing.', '', 1)):
            self.refused('needs these parts', self.commit_release('0.1.0', text=text), CANDIDATE)

    def test_release_refuses_incomplete_step_list(self):
        folder = self.repo / 'yard/store/src/store/migrations'
        (folder / '0000_baseline.sql').write_text('SELECT 1;\n')
        self.commit = self.commit_release('0.1.0')
        self.refused('release list lacks data steps', self.commit, CANDIDATE)

    def test_release_refuses_missing_previous_line(self):
        folder = self.repo / 'yard/store/src/store/migrations'
        manifest = folder / 'released.txt'
        manifest.write_text('# released steps\n1.0.0 migrations/0000_baseline.sql ' + 'a' * 64 + '\n')
        self.commit_release('1.0.0')
        git(self.repo, 'tag', 'v1.0.0')
        # A pre-extraction final tag has the same manifest at its old path.
        old_folder = self.repo / 'yard/src/store/migrations'
        old_folder.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(folder), old_folder)
        self.commit_release('1.0.0')
        git(self.repo, 'tag', '-f', 'v1.0.0')
        shutil.move(str(old_folder), folder)
        self.commit = self.commit_release('1.1.0')
        self.fresh()
        self.ok(self.commit, 'v1.1.0-rc.1')
        self.fresh()
        manifest.write_text('# released steps\n')
        self.commit = self.commit_release('1.1.0')
        self.refused('release list lacks a line from v1.0.0', self.commit, 'v1.1.0-rc.1')

    def test_candidate_is_a_prerelease_of_committed_files(self):
        deploy = self.repo / 'yard/deploy'
        for name in ('systemd/yardd.service', 'launchd/dev.yard.worker.plist', 'macos/check-lane.sh', 'starter/charter.md', 'yard-update.py', 'install-update-helper.sh'):
            (deploy / name).write_text('different working copy\n')
        self.ok(self.commit, CANDIDATE)
        assets = self.files(1)
        self.assertEqual(list(assets)[-1], 'SHA256SUMS')
        sums = bytes.fromhex(assets.pop('SHA256SUMS')).decode()
        for name, data in assets.items():
            self.assertIn(hashlib.sha256(bytes.fromhex(data)).hexdigest()+'  '+name, sums)
        with tarfile.open(fileobj=io.BytesIO(bytes.fromhex(assets['yard-linux-x86_64.tar.gz'])), mode='r:gz') as t:
            paths = git(self.repo, 'ls-tree', '-r', '--name-only', self.commit, '--',
                'yard/deploy/systemd', 'yard/deploy/launchd', 'yard/deploy/macos',
                'yard/deploy/starter', 'yard/deploy/setup', 'yard/deploy/yard-update.py',
                'yard/deploy/install-update-helper.sh', 'yard/deploy/INSTALL.md').splitlines()
            for name in ('yard', 'yardd', 'briefs/test.md', *(p.removeprefix('yard/') for p in paths)):
                self.assertIn(name, t.getnames())
            for path in paths:
                expected = subprocess.check_output(['git', 'show', self.commit + ':' + path], cwd=self.repo)
                self.assertEqual(t.extractfile(path.removeprefix('yard/')).read(), expected, path)
        self.ok('--publish', CANDIDATE)
        release = self.load()['releases'][0]
        self.assertEqual((release['draft'], release['prerelease']), (False, True))
        self.assertNotEqual(self.invoke('--discard', CANDIDATE).returncode, 0)

    def test_final_release_is_the_candidates_files(self):
        self.refused('no candidate', self.commit, FINAL)
        self.ok(self.commit, CANDIDATE)
        self.refused('still a draft', self.commit, FINAL)
        self.ok('--publish', CANDIDATE)
        published = self.load()
        changed = json.loads(json.dumps(published))
        changed['assets'][0]['data'] = b'changed'.hex()
        self.save(changed)
        self.refused('checksum differs', self.commit, FINAL)
        # The CI files are gone by now; only the candidate is read.
        published['artifacts'] = []
        self.save(published)
        checked = self.files(1)
        # A file that changes once read: what was checked is what goes up.
        published['assets'][0]['then'] = b'changed'.hex()
        self.save(published)
        self.ok(self.commit, FINAL)
        self.assertEqual(self.files(2), checked)
        # The candidate's file is now changed, its sums are not.
        self.refused('checksum differs', '--publish', FINAL)

    def test_publish_refuses_each_missing_gate_and_bad_lines(self):
        self.commit = self.commit_release('1.0.0')
        self.final_draft('1.0.0')
        drafted = self.load()
        for index, line in enumerate(self.passing()):
            with self.subTest(gate=line['gate'], tool=line.get('tool')):
                self.records.unlink()
                self.write(self.passing()[:index] + self.passing()[index + 1:])
                self.refused(line.get('tool', line['gate']), '--publish', 'v1.0.0')
        no_suite = json.loads(json.dumps(drafted))
        for a in no_suite['assets']:
            if a['name'] == 'checks.jsonl': a['data'] = ''
        self.save(no_suite); self.write(self.passing())
        self.refused('suite: no line', '--publish', 'v1.0.0')
        self.save(drafted)
        self.write(self.passing()[1:] + [self.line('interview-ubuntu', commit='0' * 40)])
        self.refused('interview-ubuntu: no line', '--publish', 'v1.0.0')
        for extra in ({'host': 'x'}, {'versions': {'yard': 'somebody'}}):
            self.write(self.passing() + [self.line('round', **extra)])
            self.refused('field', '--publish', 'v1.0.0')
        self.write(self.passing())
        self.ok('--publish', 'v1.0.0')
        release = self.load()['releases'][1]
        self.assertEqual((release['draft'], release['prerelease']), (False, False))

    def test_what_a_tool_result_does_to_the_release(self):
        yes = ('--owner-yes', 'Codex=P-12')
        table = (
            ('Codex', 'failed', (), False, False),
            ('Codex', 'failed', yes, True, False),
            ('Pi', 'failed', ('--owner-yes', 'Pi=P-12'), False, False),  # not named in the notes
            ('Codex', 'not tested', (), True, False),
            ('Claude Code', 'failed', ('--owner-yes', 'Claude Code=P-12'), False, False),
            ('Claude Code', 'not tested', (), False, False),
        )
        for number, column in (('0.1.0', 3), ('1.0.0', 4)):
            self.commit = self.commit_release(number)
            self.final_draft(number)
            drafted = self.load()
            needed = ['suite', 'interview-ubuntu', 'interview-mac', 'update-ubuntu']
            if number == '1.0.0':
                needed += ['update-mac', 'round']
            for gate in needed:
                for result in ('failed', 'not tested'):
                    with self.subTest(number=number, gate=gate, result=result):
                        self.write([x for x in self.passing() if x['gate'] != gate] + [self.line(gate, result)])
                        self.refused(f'{gate}: {result}', '--publish', f'v{number}')
            if number != '1.0.0':
                with self.subTest('an ordinary release needs no Mac update and no round'):
                    self.records.unlink()
                    self.write([x for x in self.passing() if x['gate'] not in ('update-mac', 'round')])
                    self.ok('--publish', f'v{number}')
            for row in table:
                tool, result, options = row[:3]
                with self.subTest(number=number, tool=tool, result=result, options=options):
                    self.save(drafted); self.records.unlink()
                    self.write([x for x in self.passing() if x.get('tool') != tool] + [self.line('tools', result, tool)])
                    if not row[column]:
                        self.refused(f'tools ({tool})', '--publish', f'v{number}', *options)
                        continue
                    self.ok('--publish', f'v{number}', *options)
                    body = self.load()['releases'][1]['body']
                    self.assertIn(f'| {tool} | - | {result} | none |', body)
                    said = [json.loads(x) for x in self.records.read_text().splitlines() if 'owner' in x]
                    self.assertEqual([(x['owner'], x['post']) for x in said], [('owner said yes', 'P-12')] if options else [])

    def test_table_names_the_last_release_a_tool_passed_in(self):
        self.final_draft()
        versions = {'codex': '1.2', 'ubuntu': '24.04', 'yard': '0.1.0'}
        self.write([x for x in self.passing() if x.get('tool') != 'Codex']
                   + [self.line('tools', tool='Codex', versions=versions)])
        self.ok('--publish', FINAL)
        self.assertIn('| Codex | 1.2 | passed | 0.1.0 |', self.load()['releases'][1]['body'])
        self.commit = self.commit_release('0.2.0')
        state = self.load()
        self.fresh()
        fresh = self.load()
        fresh.update(releases=state['releases'], assets=state['assets'], made=state['made'], next=state['next'])
        self.save(fresh)
        self.ok(self.commit, 'v0.2.0-rc.1')
        self.assertIn('| Codex | - | not tested | 0.1.0 |', self.load()['releases'][-1]['body'])

    def test_publish_refuses_changed_missing_extra_or_missing_sums(self):
        self.ok(self.commit, CANDIDATE)
        original = self.load()
        for mode in ('changed', 'missing', 'extra', 'no-sums', 'tag', 'duplicates'):
            with self.subTest(mode=mode):
                d = json.loads(json.dumps(original))
                if mode == 'changed': d['assets'][0]['data'] = b'changed'.hex()
                if mode == 'missing': d['assets'].pop(0)
                if mode == 'extra': d['assets'].append({'id':999,'release':1,'name':'extra','data':'00'})
                if mode == 'no-sums': d['assets'] = [a for a in d['assets'] if a['name'] != 'SHA256SUMS']
                if mode == 'tag': d['tag'] = True
                if mode == 'duplicates': d['releases'].append(dict(d['releases'][0], id=2))
                self.save(d); self.assertNotEqual(self.invoke('--publish', CANDIDATE).returncode, 0)
                self.assertTrue(self.load()['releases'][0]['draft'])

    def test_discard_draft(self):
        self.ok(self.commit, CANDIDATE)
        self.ok('--discard', CANDIDATE)
        self.assertEqual(self.load()['releases'], [])
        self.assertNotEqual(self.invoke('--discard', CANDIDATE).returncode, 0)


if __name__ == '__main__': unittest.main()
