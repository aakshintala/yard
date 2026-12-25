#!/usr/bin/env python3
"""Exercise install-users.sh with a persistent, in-memory directory service."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent.parent / 'deploy/macos/install-users.sh'
STUB = r'''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
p = Path(os.environ['STATE'])
s = json.loads(p.read_text())
cmd = Path(sys.argv[0]).name
a = sys.argv[1:]
s['calls'].append([cmd] + a)
rc = 0
if cmd == 'id':
    print('0' if len(a) == 1 else '450')
elif cmd == 'dscl':
    op = a[1]
    if op == '-list':
        key = 'users' if a[2] == '/Users' else 'groups'
        attr = a[3]
        for name, data in s[key].items():
            if attr in data: print(name, data[attr])
    else:
        _, key, name = a[2].split('/')
        key = key.lower()
        if op == '-read':
            if name not in s[key]: rc = 1
            elif len(a) > 3:
                if a[3] not in s[key][name]: rc = 1
                else: print(a[3] + ':', s[key][name][a[3]])
        elif op == '-create':
            obj = s[key].setdefault(name, {})
            if len(a) > 3: obj[a[3]] = a[4]
elif cmd == 'dseditgroup':
    if a[1] == 'checkmember':
        rc = 0 if a[3] in s['members'].get(a[4], []) else 1
    else:
        members = s['members'].setdefault(a[-1], [])
        if a[3] not in members: members.append(a[3])
elif cmd == 'install':
    s['dirs'][a[-1]] = a[1:-1]
p.write_text(json.dumps(s, sort_keys=True))
sys.exit(rc)
'''

class Installer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name)
        self.state = self.path / 'state.json'
        self.save({'users': {}, 'groups': {}, 'members': {}, 'dirs': {}, 'calls': []})
        for name in ('id', 'dscl', 'dseditgroup', 'install'):
            path = self.path / name
            path.write_text(STUB)
            path.chmod(0o755)

    def save(self, state):
        self.state.write_text(json.dumps(state))

    def load(self):
        return json.loads(self.state.read_text())

    def run_installer(self, *args):
        env = dict(os.environ, STATE=str(self.state), PATH=str(self.path) + os.pathsep + os.environ['PATH'])
        return subprocess.run(['sh', str(SCRIPT), *args], env=env, text=True, capture_output=True)

    def test_lane_only(self):
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        s = self.load()
        # Frozen from the unmodified installer: every call and its order.
        trace = json.dumps(s['calls'], separators=(',', ':')).encode()
        self.assertEqual(hashlib.sha256(trace).hexdigest(),
                         'b0a6901844dbeb5ef2ed78516e2f13e376befb852afb583b7d37c8e4905f0c34')
        self.assertEqual(set(s['users']), {'yard-worker', 'yard-lane'})
        self.assertEqual(set(s['groups']), {'yard-worker', 'yard-lane'})
        self.assertEqual(s['dirs']['/var/lib/yard-lane/run'], ['-o', 'yard-lane', '-g', 'yard-worker', '-m', '0750'])
        checks = [i for i, c in enumerate(s['calls']) if c[:3] == ['dseditgroup', '-o', 'checkmember']]
        creates = [i for i, c in enumerate(s['calls']) if c[:3] == ['dscl', '.', '-create']]
        self.assertLess(max(creates), min(checks))

    def test_home_and_repeat(self):
        for _ in range(2):
            result = self.run_installer('--home', '--role', 'alpha', '--role', 'beta')
            self.assertEqual(result.returncode, 0, result.stderr)
            s = self.load()
            s.pop('calls')
            if _ == 0: first = s
            else: self.assertEqual(s, first)
        self.assertEqual(set(first['users']), {'yard-worker', 'yard-lane', 'yard', 'yard-review', 'yard-review-run', 'yard-role-alpha', 'yard-role-beta'})
        self.assertEqual(set(first['members']['yard-clients']), {'yard', 'yard-worker', 'yard-lane', 'yard-review', 'yard-role-alpha', 'yard-role-beta'})
        self.assertIn('yard', first['members']['yard-role-alpha'])
        self.assertEqual(first['dirs']['/var/lib/yard-run'], ['-o', 'yard', '-g', 'yard-clients', '-m', '0711'])
        self.assertEqual(first['dirs']['/var/lib/yard-role-run/beta'], ['-o', 'yard-role-beta', '-g', 'yard-role-beta', '-m', '0750'])

    def test_preflight_refuses_without_changes(self):
        for case in ('bad', 'unhidden', 'admin', 'ids', 'role-only'):
            with self.subTest(case=case):
                state = {'users': {}, 'groups': {}, 'members': {}, 'dirs': {}, 'calls': []}
                args = ['--home']
                if case == 'bad': args += ['--role', 'Invalid']
                if case == 'role-only': args = ['--role', 'alpha']
                if case in ('unhidden', 'admin'):
                    state['users']['yard-lane'] = {'IsHidden': '0' if case == 'unhidden' else '1'}
                    if case == 'admin': state['members']['admin'] = ['yard-lane']
                if case == 'ids':
                    state['users'] = {f'other{i}': {'UniqueID': str(i)} for i in range(450, 500)}
                self.save(state)
                result = self.run_installer(*args)
                self.assertNotEqual(result.returncode, 0, case)
                actual = self.load()
                actual.pop('calls')
                state.pop('calls')
                self.assertEqual(actual, state, case)
                self.assertTrue(result.stderr, case)

if __name__ == '__main__':
    unittest.main()
