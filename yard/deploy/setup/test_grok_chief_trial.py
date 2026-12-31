"""Separate Grok trial entry point, with no real login or model."""
import json
import os
import shlex
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).parent


class GrokTrialTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        bindir = self.root / 'bin'
        bindir.mkdir()
        fake = bindir / 'grok'
        fake.write_text('''#!/usr/bin/python3
import json, os, sys
with open(os.environ['CALLS'], 'a') as f:
    f.write(json.dumps([sys.argv[1:], 'XAI_API_KEY' in os.environ]) + '\\n')
if sys.argv[1:] == ['whoami'] and os.environ.get('LOGIN_FAIL'):
    sys.exit(1)
if '--resume' in sys.argv and os.environ.get('MISSING'):
    print('No session found', file=sys.stderr)
    sys.exit(1)
''')
        fake.chmod(0o755)
        self.calls = self.root / 'calls'
        self.env = {**os.environ, 'HOME': str(self.root),
                    'XDG_STATE_HOME': str(self.root / 'state'),
                    'PATH': f'{bindir}:/usr/bin:/bin', 'CALLS': str(self.calls),
                    'XAI_API_KEY': 'not-a-real-key'}
        self.session = self.root / 'state/yard/grok-chief-trial/session'

    def run_trial(self, *args):
        return subprocess.run(['sh', str(HERE / 'grok-chief-trial'), *args],
                              env=self.env, text=True, capture_output=True)

    def calls_made(self):
        return [json.loads(line) for line in self.calls.read_text().splitlines()]

    def test_start_resume_boot_and_missing_id_preserve_chat(self):
        self.assertEqual(self.run_trial().returncode, 0)
        session_id = self.session.read_text().strip()
        first = self.calls_made()[-1]
        self.assertIn('--session-id', first[0])
        self.assertIn(session_id, first[0])
        self.assertIn('read-only trial', first[0][-1])
        self.assertFalse(first[1])
        self.assertEqual(self.run_trial().returncode, 0)
        self.assertEqual(self.calls_made()[-1][0][-2:], ['--resume', session_id])
        self.assertEqual(self.run_trial('--boot').returncode, 0)
        boot = self.calls_made()[-1][0]
        self.assertIn(session_id, boot)
        self.assertIn('reopened after a restart', boot[-1])
        self.env['MISSING'] = '1'
        result = self.run_trial('--boot')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('session id was kept', result.stderr)
        self.assertEqual(self.session.read_text().strip(), session_id)
        self.assertEqual(self.calls_made()[-1][0], boot)

    def test_failed_login_cannot_start_or_replace_chat(self):
        self.env['LOGIN_FAIL'] = '1'
        result = self.run_trial('--boot')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('login check failed', result.stderr)
        self.assertFalse(self.session.exists())
        self.assertEqual(self.calls_made()[0][0], ['whoami'])
        self.assertEqual(len(self.calls_made()), 1)

    def test_service_template_reopens_the_named_chat_with_boot_message(self):
        self.assertEqual(self.run_trial().returncode, 0)
        session_id = self.session.read_text().strip()
        tmux = self.root / 'bin/tmux'
        tmux.write_text('#!/bin/sh\nshift 6\nexec "$@"\n')
        tmux.chmod(0o755)
        unit = (HERE / 'grok-chief-trial.service').read_text().splitlines()
        self.assertIn('Type=forking', unit)
        command = next(line.removeprefix('ExecStart=') for line in unit
                       if line.startswith('ExecStart='))
        argv = shlex.split(command)
        self.assertEqual(argv, ['/usr/bin/tmux', '-L', 'yard-grok-chief-trial',
                                'new-session', '-d', '-s', 'yard-grok-chief-trial',
                                '/bin/sh', '/absolute/path/to/yard/deploy/setup/grok-chief-trial',
                                '--boot'])
        argv[0] = str(tmux)
        argv[-2] = str(HERE / 'grok-chief-trial')
        result = subprocess.run(argv, env=self.env,
                                text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        call = self.calls_made()[-1][0]
        self.assertIn(session_id, call)
        self.assertIn('reopened after a restart', call[-1])

    def test_first_boot_also_sends_restart_message(self):
        self.assertEqual(self.run_trial('--boot').returncode, 0)
        self.assertIn('reopened after a restart', self.calls_made()[-1][0][-1])


if __name__ == '__main__':
    unittest.main()
