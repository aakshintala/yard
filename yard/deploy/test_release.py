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
SCRIPT = ROOT / 'yard/deploy/release.sh'
FAKE = r'''#!/usr/bin/env python3
import json, os, pathlib, sys
from urllib.parse import urlparse, parse_qs
s = pathlib.Path(os.environ['FAKE_STATE'])
d = json.loads(s.read_text())
a = sys.argv[1:]
if any(os.environ['GH_TOKEN'] in arg for arg in a):
 print('credential passed in argv', file=sys.stderr); sys.exit(1)
if a[:2] == ['repo', 'view']:
 print(json.dumps({'nameWithOwner':'owner/repo'})); sys.exit()
p = a[1]; method = a[a.index('--method')+1] if '--method' in a else 'GET'
if method == 'POST' and p.endswith('/releases'):
 body = json.load(sys.stdin); d['made'] += 1
 d['releases'].append({'id': 1, 'tag_name':body['tag_name'], 'draft':True}); out=d['releases'][-1]
elif method == 'POST' and 'uploads.github.com' in p:
 name=parse_qs(urlparse(p).query)['name'][0]; data=pathlib.Path(a[a.index('--input')+1]).read_bytes().hex()
 d['assets'].append({'id':len(d['assets'])+100, 'name':name, 'data':data}); out={}
elif method == 'PATCH':
 d['releases'][0]['draft']=False; out={}
elif method == 'DELETE':
 d['releases']=[]; out={}
elif '/git/matching-refs/' in p: out=[{'ref':'refs/tags/v1'}] if d['tag'] else []
elif '/compare/' in p: out={'status':d['compare']}
elif '/actions/workflows/' in p: out={'name':'yard','path':'.github/workflows/yard.yml'}
elif '/check-runs?' in p: out=[{'check_runs':d['checks']}]
elif '/status?' in p: out=[{'statuses':d['statuses']}]
elif '/actions/runs?' in p: out=[{'workflow_runs':d['runs']}]
elif '/actions/runs/' in p: out=[{'artifacts':d['artifacts']}]
elif '/actions/artifacts/' in p:
 ident=int(p.split('/')[-2]); sys.stdout.buffer.write(bytes.fromhex(d['builds'][str(ident)])); sys.exit()
elif '/releases/assets/' in p:
 ident=int(p.split('/')[-1]); sys.stdout.buffer.write(bytes.fromhex(next(x['data'] for x in d['assets'] if x['id']==ident))); sys.exit()
elif '/releases/1/assets' in p: out=[d['assets']]
elif '/releases?' in p: out=[d['releases']]
else: raise Exception(a)
s.write_text(json.dumps(d)); print(json.dumps(out))
'''


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.dir = Path(self.temp.name)
        gh = self.dir / 'gh'; gh.write_text(FAKE); gh.chmod(0o755)
        self.state = self.dir / 'state'
        self.commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
        self.script = SCRIPT
        builds = {}; artifacts = []
        for i, name in enumerate(('yard-release-linux', 'yard-release-macos'), 1):
            stream = io.BytesIO()
            with zipfile.ZipFile(stream, 'w') as z:
                for binary in ('yard', 'yardd'):
                    z.writestr(binary, '#!/bin/sh\n[ -z "$GH_TOKEN$YARD_TOKEN$YARD_TOKEN_FILE$SENTINEL_SECRET" ] || exit 42\necho ' + self.commit[:12] + '\n')
                z.writestr('briefs/test.md', 'brief from CI')
            data = stream.getvalue(); builds[str(i)] = data.hex()
            artifacts.append({'id':i, 'name':name, 'expired':False, 'digest':'sha256:'+hashlib.sha256(data).hexdigest()})
        self.save({'commit':self.commit, 'builds':builds, 'artifacts':artifacts, 'releases':[], 'assets':[], 'made':0, 'tag':False, 'compare':'ahead', 'runs':[{'id':7,'workflow_id':4,'name':'yard','path':'.github/workflows/yard.yml','head_sha':self.commit,'event':'push','head_branch':'main','status':'completed','conclusion':'success'}], 'checks':[{'name':'check-macos','status':'completed','conclusion':'success','id':1,'check_suite':{'id':1}}], 'statuses':[{'state':'success'}]})

    def save(self, state): self.state.write_text(json.dumps(state))
    def load(self): return json.loads(self.state.read_text())
    def invoke(self, *args):
        token = 'sentinel-secret-never-print-or-pass'
        env = dict(os.environ, PATH=str(self.dir)+os.pathsep+os.environ['PATH'], FAKE_STATE=str(self.state), GH_TOKEN=token, YARD_TOKEN=token, YARD_TOKEN_FILE=token, SENTINEL_SECRET=token)
        result = subprocess.run(['sh', str(self.script), *args], cwd=ROOT, env=env, capture_output=True, text=True)
        self.assertNotIn(token, result.stdout)
        self.assertNotIn(token, result.stderr)
        return result
    def create(self): return self.invoke(self.commit, 'v1')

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

    def test_archive_and_publish(self):
        # Use a separate checkout whose files deliberately disagree with HEAD.
        # The producer itself is copied in so this also tests uncommitted fixes.
        clone = self.dir / 'checkout'
        subprocess.run(['git', 'clone', '--shared', '--no-checkout', '--quiet', str(ROOT), str(clone)], check=True)
        subprocess.run(['git', 'checkout', 'HEAD', '--', 'yard/deploy'], cwd=clone, check=True)
        shutil.copy2(ROOT / 'yard/deploy/release.py', clone / 'yard/deploy/release.py')
        shutil.copy2(SCRIPT, clone / 'yard/deploy/release.sh')
        for name in ('systemd/yardd.service', 'launchd/dev.yard.worker.plist', 'macos/check-lane.sh', 'starter/charter.md', 'yard-update.py', 'install-update-helper.sh'):
            (clone / 'yard/deploy' / name).write_text('different working copy\n')
        self.script = clone / 'yard/deploy/release.sh'
        p = self.create(); self.assertEqual(p.returncode, 0, p.stderr)
        d = self.load(); names = [x['name'] for x in d['assets']]
        self.assertEqual(names[-1], 'SHA256SUMS')
        checks = bytes.fromhex(d['assets'][-1]['data']).decode()
        for a in d['assets'][:-1]:
            self.assertIn(hashlib.sha256(bytes.fromhex(a['data'])).hexdigest()+'  '+a['name'], checks)
        linux = next(a for a in d['assets'] if a['name'] == 'yard-linux-x86_64.tar.gz')
        with tarfile.open(fileobj=io.BytesIO(bytes.fromhex(linux['data'])), mode='r:gz') as t:
            for name in ('yard', 'yardd', 'briefs/test.md', 'deploy/INSTALL.md', 'deploy/systemd/yardd.service', 'deploy/launchd/dev.yard.worker.plist', 'deploy/macos/check-lane.sh', 'deploy/yard-update.py', 'deploy/install-update-helper.sh', 'deploy/starter/charter.md'):
                self.assertIn(name, t.getnames())
                if name.startswith('deploy/'):
                    expected = subprocess.check_output(['git', 'show', self.commit+':yard/'+name], cwd=ROOT)
                    self.assertEqual(t.extractfile(name).read(), expected, name)
            paths = subprocess.check_output(['git', 'ls-tree', '-r', '--name-only', self.commit, '--',
                'yard/deploy/systemd', 'yard/deploy/launchd', 'yard/deploy/macos',
                'yard/deploy/starter', 'yard/deploy/setup', 'yard/deploy/yard-update.py',
                'yard/deploy/install-update-helper.sh'], cwd=ROOT, text=True).splitlines()
            for path in paths:
                name = path.removeprefix('yard/')
                self.assertIn(name, t.getnames())
                self.assertEqual(t.extractfile(name).read(), subprocess.check_output(['git', 'show', self.commit + ':' + path], cwd=ROOT), name)
        p = self.invoke('--publish', 'v1'); self.assertEqual(p.returncode, 0, p.stderr)
        self.assertFalse(self.load()['releases'][0]['draft'])
        self.assertNotEqual(self.invoke('--discard', 'v1').returncode, 0)

    def test_publish_refuses_changed_missing_extra_or_missing_sums(self):
        self.assertEqual(self.create().returncode, 0)
        original = self.load()
        for mode in ('changed', 'missing', 'extra', 'no-sums', 'tag', 'duplicates'):
            with self.subTest(mode=mode):
                d = json.loads(json.dumps(original))
                if mode == 'changed': d['assets'][0]['data'] = b'changed'.hex()
                if mode == 'missing': d['assets'].pop(0)
                if mode == 'extra': d['assets'].append({'id':999,'name':'extra','data':'00'})
                if mode == 'no-sums': d['assets'].pop()
                if mode == 'tag': d['tag'] = True
                if mode == 'duplicates': d['releases'].append(dict(d['releases'][0], id=2))
                self.save(d); self.assertNotEqual(self.invoke('--publish','v1').returncode, 0)
                self.assertTrue(self.load()['releases'][0]['draft'])

    def test_discard_draft(self):
        self.assertEqual(self.create().returncode, 0)
        self.assertEqual(self.invoke('--discard', 'v1').returncode, 0)
        self.assertEqual(self.load()['releases'], [])
        self.assertNotEqual(self.invoke('--discard', 'v1').returncode, 0)


if __name__ == '__main__': unittest.main()
