import hashlib
import io
import json
import os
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
elif '/actions/workflows/' in p: out=[{'workflow_runs':[{'id':7,'head_sha':d['commit'],'event':'push','head_branch':'main','status':'completed','conclusion':d['conclusion']}]}]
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
        builds = {}; artifacts = []
        for i, name in enumerate(('yard-release-linux', 'yard-release-macos'), 1):
            stream = io.BytesIO()
            with zipfile.ZipFile(stream, 'w') as z:
                for binary in ('yard', 'yardd'):
                    z.writestr(binary, '#!/bin/sh\necho ' + self.commit[:12] + '\n')
                z.writestr('briefs/test.md', 'brief from CI')
            data = stream.getvalue(); builds[str(i)] = data.hex()
            artifacts.append({'id':i, 'name':name, 'expired':False, 'digest':'sha256:'+hashlib.sha256(data).hexdigest()})
        self.save({'commit':self.commit, 'builds':builds, 'artifacts':artifacts, 'releases':[], 'assets':[], 'made':0, 'tag':False, 'compare':'ahead', 'conclusion':'success'})

    def save(self, state): self.state.write_text(json.dumps(state))
    def load(self): return json.loads(self.state.read_text())
    def invoke(self, *args):
        env = dict(os.environ, PATH=str(self.dir)+os.pathsep+os.environ['PATH'], FAKE_STATE=str(self.state))
        return subprocess.run(['sh', str(SCRIPT), *args], cwd=ROOT, env=env, capture_output=True, text=True)
    def create(self): return self.invoke(self.commit, 'v1')

    def test_refusals_make_nothing(self):
        original = self.load()
        for mode in ('red', 'off-main', 'expired', 'digest', 'tag'):
            with self.subTest(mode=mode):
                d = json.loads(json.dumps(original))
                if mode == 'red': d['conclusion'] = 'failure'
                if mode == 'off-main': d['compare'] = 'diverged'
                if mode == 'expired': d['artifacts'][0]['expired'] = True
                if mode == 'digest': d['artifacts'][0]['digest'] = 'sha256:bad'
                if mode == 'tag': d['tag'] = True
                self.save(d); p = self.create()
                self.assertNotEqual(p.returncode, 0, p.stderr)
                self.assertEqual(self.load()['made'], 0)

    def test_archive_and_publish(self):
        p = self.create(); self.assertEqual(p.returncode, 0, p.stderr)
        d = self.load(); names = [x['name'] for x in d['assets']]
        self.assertEqual(names[-1], 'SHA256SUMS')
        checks = bytes.fromhex(d['assets'][-1]['data']).decode()
        for a in d['assets'][:-1]:
            self.assertIn(hashlib.sha256(bytes.fromhex(a['data'])).hexdigest()+'  '+a['name'], checks)
        linux = next(a for a in d['assets'] if a['name'] == 'yard-linux-x86_64.tar.gz')
        with tarfile.open(fileobj=io.BytesIO(bytes.fromhex(linux['data'])), mode='r:gz') as t:
            for name in ('yard', 'yardd', 'briefs/test.md', 'deploy/systemd/yardd.service', 'deploy/yard-update.py', 'deploy/install-update-helper.sh', 'deploy/starter/charter.md'):
                self.assertIn(name, t.getnames())
            expected = subprocess.check_output(['git', 'show', self.commit+':yard/deploy/starter/charter.md'], cwd=ROOT)
            self.assertEqual(t.extractfile('deploy/starter/charter.md').read(), expected)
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
