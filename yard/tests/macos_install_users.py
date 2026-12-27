#!/usr/bin/env python3
"""Exercise install-users.sh with a persistent, in-memory directory service."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent.parent / 'deploy/macos/install-users.sh'
STUB = r'''#!/usr/bin/env -S python3 -S
import json, os, sys
p = os.environ['STATE']
with open(p) as state:
    s = json.load(state)
cmd = os.path.basename(sys.argv[0])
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
    for path in a[7:]: s['dirs'][path] = a[1:7]
elif cmd == 'sudo':
    if '-g' in a:
        print('sudo: group selection not permitted', file=sys.stderr)
        rc = 1
    else:
        user, group, mode, path = a[-4:]
        s['dirs'][path] = ['-o', user, '-g', group, '-m', mode]
elif cmd == 'perl':
    user, group, mode, path = a[-4:]
    s['dirs'][path] = ['-o', user, '-g', group, '-m', mode]
with open(p, 'w') as state:
    json.dump(s, state, sort_keys=True)
sys.exit(rc)
'''

class Installer(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name)
        self.state = self.path / 'state.json'
        self.save({'users': {}, 'groups': {}, 'members': {}, 'dirs': {}, 'calls': []})
        for name in ('id', 'dscl', 'dseditgroup', 'install', 'sudo', 'perl'):
            path = self.path / name
            path.write_text(STUB)
            path.chmod(0o755)

    def save(self, state):
        self.state.write_text(json.dumps(state))

    def load(self):
        return json.loads(self.state.read_text())

    def run_installer(self, *args, locale=None):
        env = dict(os.environ, STATE=str(self.state), PATH=str(self.path) + os.pathsep + os.environ['PATH'])
        if locale is not None: env['LC_ALL'] = locale
        script = SCRIPT
        # A supplied fixture link locates the review home in the disposable tree.
        if 'FIXTURE_LINK' in env:
            script = self.path / 'fixture-installer.sh'
            script.write_text(SCRIPT.read_text().replace('/var/lib/yard-review-run',
                                                       str(Path(env['FIXTURE_LINK']).parent)))
        return subprocess.run(['sh', str(script), *args], env=env, text=True, encoding='utf-8', capture_output=True)

    def test_lane_only(self):
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        s = self.load()
        account_calls = [c for c in s['calls'] if c[0] == 'sudo']
        self.assertEqual(len(account_calls), 8)
        self.assertTrue(all(c[1] == '-u' and '-g' not in c[1:4] for c in account_calls))
        group_calls = [c for c in s['calls'] if c[0] == 'perl']
        self.assertEqual(len(group_calls), 1)
        self.assertEqual(group_calls[0][-4:], ['yard-lane', 'yard-worker', '0750', '/var/lib/yard-lane/run'])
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
            account_calls = [c for c in s['calls'] if c[0] in ('sudo', 'perl')]
            # Calls from prior runs stay in the trace.
            account_calls = account_calls[-13:]
            self.assertEqual(len(account_calls), 13)
            self.assertEqual({c[-1] for c in account_calls if c[:3] == ['sudo', '-u', 'yard-review-run']},
                             {'/var/lib/yard-review-run/' + d for d in ('clones', 'worktrees', 'jobs', 'tmp')})
            self.assertTrue(all('-g' not in c[1:4] for c in account_calls if c[0] == 'sudo'))
            self.assertEqual([c[-4:] for c in account_calls if c[0] == 'perl'],
                             [['yard-lane', 'yard-worker', '0750', '/var/lib/yard-lane/run']])
            s.pop('calls')
            if _ == 0: first = s
            else: self.assertEqual(s, first)
        users = {'yard-worker', 'yard-lane', 'yard', 'yard-review', 'yard-review-run', 'yard-role-alpha', 'yard-role-beta'}
        self.assertEqual(set(first['users']), users)
        self.assertEqual(set(first['groups']), users | {'yard-clients'})
        for name in users:
            user = first['users'][name]
            group = first['groups'][name]
            self.assertEqual(user['IsHidden'], '1')
            self.assertEqual(user['Password'], '*')
            self.assertEqual(user['PrimaryGroupID'], group['PrimaryGroupID'])
            self.assertEqual(user['NFSHomeDirectory'], '/var/lib/' + name)
            self.assertEqual(user['UserShell'], '/bin/zsh' if name in {'yard-lane', 'yard-review-run', 'yard-role-alpha', 'yard-role-beta'} else '/usr/bin/false')
            self.assertEqual(group['Password'], '*')
        self.assertEqual(set(first['members']['yard-clients']), users - {'yard-review-run'})
        self.assertIn('yard', first['members']['yard-worker'])
        self.assertIn('yard-review', first['members']['yard-review-run'])
        for role in ('alpha', 'beta'):
            self.assertIn('yard', first['members']['yard-role-' + role])
        expected = {
            '/var/lib': ('root', 'wheel', '0755'),
            '/etc/yard': ('root', 'wheel', '0755'),
            '/var/lib/yard-worker': ('yard-worker', 'yard-worker', '0750'),
            '/var/lib/yard-worker/log': ('yard-worker', 'yard-worker', '0700'),
            '/var/lib/yard-lane': ('yard-lane', 'yard-worker', '0710'),
            '/var/lib/yard-lane/run': ('yard-lane', 'yard-worker', '0750'),
            '/var/lib/yard': ('yard', 'yard', '0700'),
            '/var/lib/yard-run': ('yard', 'yard-clients', '0711'),
            '/var/lib/yard-review': ('yard-review', 'yard-review', '0750'),
            '/var/lib/yard-review-run': ('yard-review-run', 'yard-review-run', '0700'),
            '/var/lib/yard-role-run': ('root', 'wheel', '0755'),
        }
        for directory in ('clones', 'worktrees', 'jobs', 'tmp', 'log', '.config', '.config/yard'):
            expected['/var/lib/yard-lane/' + directory] = ('yard-lane', 'yard-lane', '0700')
        for directory in ('clones', 'worktrees', 'jobs', 'tmp'):
            expected['/var/lib/yard-review-run/' + directory] = ('yard-review-run', 'yard-review-run', '0700')
        for role in ('alpha', 'beta'):
            account = 'yard-role-' + role
            expected['/var/lib/' + account] = (account, account, '0700')
            expected['/var/lib/yard-role-run/' + role] = (account, account, '0750')
        self.assertEqual(first['dirs'], {path: ['-o', owner, '-g', group, '-m', mode]
                                         for path, (owner, group, mode) in expected.items()})

    def test_review_directories_reject_existing_links(self):
        script = self.path / 'installer.sh'
        script.write_text(SCRIPT.read_text().replace('/var/lib/yard-review-run', str(self.path / 'review')))
        review = self.path / 'review'
        review.mkdir()
        target = self.path / 'target'
        target.mkdir(mode=0o755)
        stub = STUB.replace("for path in a[7:]: s['dirs'][path] = a[1:7]",
                            "for path in a[7:]:\n        s['dirs'][path] = a[1:7]\n        if os.path.islink(path): os.chmod(path, int(a[6], 8))")
        (self.path / 'install').write_text(stub)
        env = dict(os.environ, STATE=str(self.state), PATH=str(self.path) + os.pathsep + os.environ['PATH'])
        probe = review / 'probe'
        probe.symlink_to(target, target_is_directory=True)
        result = subprocess.run([str(self.path / 'install'), '-d', '-o', 'owner', '-g', 'group',
                                 '-m', '0700', str(probe)], env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(target.stat().st_mode & 0o777, 0o700)
        probe.unlink()
        target.chmod(0o755)
        for name in ('clones', 'worktrees', 'jobs', 'tmp'):
            with self.subTest(name=name):
                link = review / name
                link.symlink_to(target, target_is_directory=True)
                before = target.stat()
                result = subprocess.run(['sh', str(script), '--home'], env=env, text=True, capture_output=True)
                after = target.stat()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(str(link), result.stderr)
                self.assertEqual((after.st_uid, after.st_gid, after.st_mode),
                                 (before.st_uid, before.st_gid, before.st_mode))
                link.unlink()

    def test_account_folder_creates_and_preserves_a_correct_folder(self):
        sudo = self.path / 'sudo'
        sudo.write_text('#!/bin/sh\n[ "$1" = -u ] && [ "$3" != -g ] || exit 1\nshift 2\nexec "$@"\n')
        stat = self.path / 'stat'
        stat.write_text('''#!/usr/bin/env python3
import os, sys
kind, path = sys.argv[2:]
if kind == '%Su': print('account')
elif kind == '%Sg': print('account')
elif kind == '%Lp': print(format(os.stat(path).st_mode & 0o7777, 'o'))
''')
        stat.chmod(0o755)
        text = SCRIPT.read_text()
        helper = text[text.index('account_folder() {'):text.index('# The first id from 450')]
        path = self.path / 'folder'
        env = dict(os.environ, PATH=str(self.path) + os.pathsep + os.environ['PATH'])
        cmd = ['sh', '-c', helper + '\naccount_folder account account 0700 "$1"', 'sh', str(path)]
        result = subprocess.run(cmd, env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(path.stat().st_mode & 0o777, 0o700)
        before = path.stat()
        result = subprocess.run(cmd, env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(path.stat().st_ctime_ns, before.st_ctime_ns)
        path.chmod(0o755)
        result = subprocess.run(cmd, env=env, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(path.stat().st_mode & 0o777, 0o700)

    def test_socket_credential_drop_compiles(self):
        text = SCRIPT.read_text()
        program = text.split("    perl -e '\n", 1)[1].split("\n    ' --", 1)[0]
        result = subprocess.run(['/usr/bin/perl', '-c', '-e', program], text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertLess(program.index('POSIX::setgid($gid)'), program.index('POSIX::setuid($uid)'))
        self.assertLess(program.index('POSIX::setuid($uid)'), program.index('exec @command'))

    def test_all_account_directories_reject_links_and_files(self):
        lib = self.path / 'lib'
        for home in ('yard-worker', 'yard-lane', 'yard-review-run'):
            (lib / home).mkdir(parents=True)
        (lib / 'yard-lane/.config').mkdir()
        script = self.path / 'installer.sh'
        script.write_text(SCRIPT.read_text().replace('/var/lib', str(lib)))
        env = dict(os.environ, STATE=str(self.state), PATH=str(self.path) + os.pathsep + os.environ['PATH'])
        paths = ['yard-worker/log'] + ['yard-lane/' + p for p in
                ('clones', 'worktrees', 'jobs', 'tmp', 'log', '.config', '.config/yard', 'run')]
        paths += ['yard-review-run/' + p for p in ('clones', 'worktrees', 'jobs', 'tmp')]
        target = self.path / 'target'
        target.mkdir(mode=0o755)
        for name in paths:
            for kind in ('link', 'file'):
                with self.subTest(name=name, kind=kind):
                    path = lib / name
                    if path.is_dir(): path.rmdir()
                    if kind == 'link': path.symlink_to(target, target_is_directory=True)
                    else: path.touch()
                    before = target.stat()
                    state = self.load()
                    result = subprocess.run(['sh', str(script), '--home'], env=env, text=True, capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(str(path), result.stderr)
                    self.assertEqual((target.stat().st_uid, target.stat().st_gid, target.stat().st_mode),
                                     (before.st_uid, before.st_gid, before.st_mode))
                    self.assertEqual({k: v for k, v in self.load().items() if k != 'calls'},
                                     {k: v for k, v in state.items() if k != 'calls'})
                    path.unlink()
                    if name == 'yard-lane/.config': path.mkdir()

    def test_preflight_refuses_without_changes(self):
        for case in ('bad', 'unhidden', 'admin', 'staff', 'ids', 'role-only'):
            with self.subTest(case=case):
                state = {'users': {}, 'groups': {}, 'members': {}, 'dirs': {}, 'calls': []}
                args = ['--home']
                if case == 'bad': args += ['--role', 'Invalid']
                if case == 'role-only': args = ['--role', 'alpha']
                if case in ('unhidden', 'admin', 'staff'):
                    state['users']['yard-lane'] = {'IsHidden': '0' if case == 'unhidden' else '1'}
                    if case in ('admin', 'staff'): state['members'][case] = ['yard-lane']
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
                if case == 'unhidden':
                    self.assertIn('yard-lane', result.stderr)
                    self.assertIn('sudo dscl . -create /Users/yard-lane IsHidden 1', result.stderr)
                if case in ('admin', 'staff'):
                    self.assertIn('yard-lane', result.stderr)
                    self.assertIn(f'sudo dseditgroup -o edit -d yard-lane -t user {case}', result.stderr)

    def test_invalid_role_names_under_utf8_locale(self):
        for role in ('Invalid', 'é', 'a.b', '', 'owner', 'admin', 'all', 'yardd', 'a' * 65):
            with self.subTest(role=role):
                state = {'users': {}, 'groups': {}, 'members': {}, 'dirs': {}, 'calls': []}
                self.save(state)
                result = self.run_installer('--home', '--role', role, locale='en_US.UTF-8')
                self.assertNotEqual(result.returncode, 0, role)
                self.assertIn('invalid role name', result.stderr)
                actual = self.load()
                actual.pop('calls')
                state.pop('calls')
                self.assertEqual(actual, state)

if __name__ == '__main__':
    unittest.main()
