#!/usr/bin/env python3
"""Mac home service contracts and the root installer's observable behaviour."""
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
PLISTS = ROOT / 'deploy/launchd'
INSTALLER = ROOT / 'deploy/macos/install-services.sh'
NAMES = ('yardd', 'review-worker', 'review-runner', 'role.template', 'fiber-hub.template')


class Services(unittest.TestCase):
    def test_plists_and_gate(self):
        with tempfile.TemporaryDirectory() as temp:
            temp = Path(temp)
            gate = temp / 'gate'
            opened = temp / 'opened'
            gate.write_text('#!/bin/sh\nexit 1\n')
            gate.chmod(0o755)
            for name in NAMES:
                path = PLISTS / f'dev.yard.{name}.plist'
                p = plistlib.loads(path.read_bytes())
                if shutil.which('plutil') and os.uname().sysname == 'Darwin':
                    subprocess.run(['plutil', '-lint', str(path)], check=True)
                self.assertEqual(p['Label'], 'dev.yard.' + name.replace('.template', '.@ROLE@'))
                self.assertEqual(p['ThrottleInterval'], 5)
                self.assertTrue(p['RunAtLoad'])
                self.assertTrue(p['AbandonProcessGroup'])
                self.assertEqual(p['ExitTimeOut'], 90)
                self.assertNotIn('/opt/homebrew', p['EnvironmentVariables']['PATH'])
                line = p['ProgramArguments'][2]
                line = line.replace('/usr/local/sbin/yard-update', str(gate))
                # Make any harness environment read observable too.
                env_file = temp / 'harness.env'
                env_file.write_text(f'touch {opened}\n')
                import re
                line = re.sub(r'f=/var/lib/[^;]+', f'f={env_file}', line)
                line = line[:line.index('exec ')] + f'exec touch {opened}'
                self.assertNotEqual(subprocess.run(['/bin/sh', '-c', line]).returncode, 0)
                self.assertFalse(opened.exists())
            p = plistlib.loads((PLISTS / 'dev.yard.yardd.plist').read_bytes())
            self.assertEqual((p['UserName'], p['GroupName']), ('yard', 'yard'))
            self.assertEqual(p['EnvironmentVariables']['YARD_CONFIG'], '/etc/yard/yard.toml')
            self.assertEqual(p['EnvironmentVariables']['CREDENTIALS_DIRECTORY'], '/etc/yard/credentials')
            self.assertEqual(p['KeepAlive'], {'SuccessfulExit': False})
            self.assertEqual(p['Umask'], 0o77)
            self.assertEqual(p['ProcessType'], 'Interactive')
            self.assertEqual(p['ProgramArguments'][:2], ['/bin/sh', '-c'])
            self.assertIn('exec /usr/local/bin/yardd', p['ProgramArguments'][2])
            for name, user, group in [('review-worker', 'yard-review', 'yard-review'),
                                      ('review-runner', 'yard-review-run', 'yard-review'),
                                      ('role.template', 'yard-role-@ROLE@', 'yard-role-@ROLE@'),
                                      ('fiber-hub.template', 'yard-role-@ROLE@', 'yard-role-@ROLE@')]:
                p = plistlib.loads((PLISTS / f'dev.yard.{name}.plist').read_bytes())
                self.assertEqual((p['UserName'], p['GroupName']), (user, group))
                self.assertTrue(p['StandardOutPath'].startswith(p['EnvironmentVariables']['HOME'] + '/'))

    def test_installer(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            deploy = root / 'deploy'
            shutil.copytree(PLISTS, deploy / 'launchd')
            (deploy / 'macos').mkdir()
            script = deploy / 'macos/install-services.sh'
            import re
            text = re.sub(r'/etc/|/var/lib/|/Library/', lambda match: str(root) + match.group(),
                          INSTALLER.read_text())
            script.write_text(text)
            bin_dir = root / 'bin'
            bin_dir.mkdir()
            # Account and filesystem stand-ins; the latter records the owner
            # specified to install, without needing root or Mac accounts.
            stub = bin_dir / 'stub'
            stub.write_text('''#!/usr/bin/env python3
import json, os, pathlib, shutil, subprocess, sys
name = pathlib.Path(sys.argv[0]).name
a = sys.argv[1:]
state = pathlib.Path(os.environ['FAKE_STATE'])
data = json.loads(state.read_text()) if state.exists() else {}
if name == 'id': print('0')
elif name == 'sudo':
    user = a[1]
    env = dict(os.environ, FAKE_USER=user)
    if os.environ.get('RACE_PATH') == a[-1]:
        p = pathlib.Path(a[-1])
        if p.exists(): p.rmdir()
        p.symlink_to(os.environ['RACE_TARGET'])
    sys.exit(subprocess.run(a[2:], env=env).returncode)
elif name == 'mkdir':
    p = pathlib.Path(a[-1]); p.mkdir()
    user = os.environ['FAKE_USER']
    data[str(p)] = dict(owner=user, group=user, mode=a[1].lstrip('0'))
elif name == 'dscl':
    if a[-1].endswith('/' + os.environ.get('MISSING', 'NEVER')): sys.exit(1)
elif name == 'stat':
    p = a[-1]; key = {'%Su':'owner', '%Sg':'group', '%Lp':'mode'}[a[1]]
    print(data.get(p, {}).get(key, 'wrong'))
elif name in ('chown', 'chgrp', 'chmod'):
    p = a[-1]; data.setdefault(p, {})[{'chown':'owner','chgrp':'group','chmod':'mode'}[name]] = a[0].lstrip('0') if name == 'chmod' else a[0]
elif name == 'install':
    directory = '-d' in a
    owner, group, mode = (a[a.index(x)+1] for x in ('-o','-g','-m'))
    args = [x for i,x in enumerate(a) if x not in ('-d','-o','-g','-m') and (i == 0 or a[i-1] not in ('-o','-g','-m'))]
    targets = args if directory else args[1:]
    for target in targets:
        p = pathlib.Path(target)
        if directory and '/var/lib/' in str(p):
            print('root must not install inside account homes', file=sys.stderr); sys.exit(1)
        if directory: p.mkdir(parents=True, exist_ok=True)
        else: p.parent.mkdir(parents=True, exist_ok=True); shutil.copyfile(args[0], p)
        data[str(p)] = dict(owner=owner, group=group, mode=mode.lstrip('0'))
state.write_text(json.dumps(data))
''')
            stub.chmod(0o755)
            for name in ('id', 'dscl', 'install', 'stat', 'chown', 'chgrp', 'chmod', 'sudo', 'mkdir'):
                (bin_dir / name).symlink_to(stub)
            for user in ('yard', 'yard-review', 'yard-review-run', 'yard-role-alpha', 'yard-role-beta'):
                (root / 'var/lib' / user).mkdir(parents=True)
            env = dict(os.environ, PATH=f'{bin_dir}:/usr/bin:/bin', FAKE_STATE=str(root / 'state'), TMPDIR=str(root))
            args = ['/bin/sh', str(script), '--role', 'alpha', '--role', 'beta', '--fiber', 'beta']
            def run(*extra, **kwargs):
                return subprocess.run(args + list(extra), env=env, text=True, capture_output=True, **kwargs)
            result = run()
            self.assertEqual(result.returncode, 0, result.stderr)
            dest = root / 'Library/LaunchDaemons'
            self.assertEqual(len(list(dest.glob('*.plist'))), 6)
            self.assertEqual(plistlib.loads((dest / 'dev.yard.fiber-hub.beta.plist').read_bytes())['UserName'], 'yard-role-beta')
            credentials = root / 'etc/yard/credentials'
            self.assertTrue(credentials.is_dir())
            import json
            state = json.loads((root / 'state').read_text())
            self.assertEqual(state[str(credentials)], dict(owner='yard', group='yard', mode='700'))
            rule = root / 'etc/newsyslog.d/yard-home.conf'
            self.assertEqual(state[str(rule)], dict(owner='root', group='wheel', mode='644'))
            self.assertEqual(rule.read_text().splitlines(), [
                '# yard Mac home logs: owner:group mode count size(KB) when flags',
                f'{root}/var/lib/yard/log/yardd.log yard:yard 600 7 10240 * JN',
                f'{root}/var/lib/yard-review/log/review-worker.log yard-review:yard-review 600 7 10240 * JN',
                f'{root}/var/lib/yard-review-run/log/review-runner.log yard-review-run:yard-review-run 600 7 10240 * JN',
                f'{root}/var/lib/yard-role-alpha/log/role.log yard-role-alpha:yard-role-alpha 600 7 10240 * JN',
                f'{root}/var/lib/yard-role-beta/log/role.log yard-role-beta:yard-role-beta 600 7 10240 * JN',
                f'{root}/var/lib/yard-role-beta/log/fiber-hub.log yard-role-beta:yard-role-beta 600 7 10240 * JN',
            ])
            before = {p.name: p.read_bytes() for p in dest.iterdir()}
            self.assertEqual(run().returncode, 0)
            self.assertEqual(before, {p.name: p.read_bytes() for p in dest.iterdir()})
            changed = dest / 'dev.yard.yardd.plist'
            changed.write_text('local change\n')
            result = run()
            self.assertIn('local change', result.stdout)
            self.assertEqual(changed.read_text(), 'local change\n')
            self.assertEqual(run('--replace').returncode, 0)
            self.assertEqual(changed.read_bytes(), before[changed.name])
            state = json.loads((root / 'state').read_text())
            state[str(credentials)]['owner'] = 'wrong'
            (root / 'state').write_text(json.dumps(state))
            self.assertEqual(run().returncode, 0)
            self.assertEqual(json.loads((root / 'state').read_text())[str(credentials)]['owner'], 'yard')
            # Replace an account's log directory at the privilege boundary.
            # The installer must refuse it without changing the keys directory.
            raced = root / 'var/lib/yard-role-beta/log'
            env['RACE_PATH'], env['RACE_TARGET'] = str(raced), str(credentials)
            result = run()
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('not a directory', result.stderr)
            self.assertEqual(json.loads((root / 'state').read_text())[str(credentials)]['owner'], 'yard')
            raced.unlink()
            del env['RACE_PATH'], env['RACE_TARGET']
            env['MISSING'] = 'yard-role-beta'
            result = run()
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('missing account: yard-role-beta', result.stderr)


if __name__ == '__main__':
    unittest.main()
