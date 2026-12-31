"""Exercise the isolated Antigravity trial with stand-in programs."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).parent
SCRIPT = HERE / 'antigravity-chief.py'


class AntigravityChiefTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.bin = self.root / 'bin'
        self.bin.mkdir()
        self.log = self.root / 'calls'
        self.env = {**os.environ, 'PATH': f'{self.bin}:/usr/bin:/bin',
                    'XDG_STATE_HOME': str(self.root / 'state'), 'CALLS': str(self.log)}
        self.program('agy', '''import json, os, sys
with open(os.environ['CALLS'], 'a') as f: f.write(json.dumps(sys.argv[1:]) + '\\n')
if sys.argv[1:3] == ['login', '--status']:
    sys.exit(int(os.environ.get('FAIL_LOGIN', '0')))
if sys.argv[1] == '-p':
    print(json.dumps({'status': 'SUCCESS', 'conversation_id': 'trial-id'}))
elif sys.argv[1] == '--conversation' and os.environ.get('MISSING_CHAT'):
    sys.exit(1)
''')
        self.program('tmux', '''import os, subprocess, sys
args = sys.argv[1:]
if 'has-session' in args: sys.exit(1)
if 'new-session' in args: sys.exit(subprocess.call(args[args.index('-s') + 2:]))
sys.exit(2)
''')

    def program(self, name, body):
        path = self.bin / name
        path.write_text('#!/usr/bin/python3\n' + body)
        path.chmod(0o755)

    def invoke(self, arg):
        return subprocess.run(['python3', str(SCRIPT), arg], env=self.env,
                              capture_output=True, text=True)

    def calls(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def test_first_start_and_boot_resume_named_conversation_with_message(self):
        first = self.invoke('boot')
        self.assertEqual(first.returncode, 0, first.stderr)
        state = self.root / 'state/yard-agy-chief-trial/conversation'
        self.assertEqual(state.read_text(), 'trial-id\n')
        self.assertEqual(state.stat().st_mode & 0o777, 0o600)
        self.assertIn('read-only trial', self.calls()[1][1])
        self.assertEqual(self.calls()[2], ['--conversation', 'trial-id'])
        second = self.invoke('boot')
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(self.calls()[-1][:3], ['--conversation', 'trial-id', '-i'])
        self.assertIn('After this restart', self.calls()[-1][3])

    def test_missing_chat_does_not_replace_saved_id(self):
        self.assertEqual(self.invoke('boot').returncode, 0)
        self.env['MISSING_CHAT'] = '1'
        self.assertNotEqual(self.invoke('boot').returncode, 0)
        self.assertEqual((self.root / 'state/yard-agy-chief-trial/conversation').read_text(), 'trial-id\n')
        self.assertEqual(sum(call[0] == '-p' for call in self.calls()), 1)

    def test_failed_login_stops_before_a_chat_is_started(self):
        self.env['FAIL_LOGIN'] = '1'
        self.assertNotEqual(self.invoke('boot').returncode, 0)
        self.assertEqual(self.calls(), [['login', '--status']])
        state = self.root / 'state/yard-agy-chief-trial'
        self.assertFalse((state / 'conversation').exists())
        self.assertIn('login', (state / 'error').read_text())


if __name__ == '__main__':
    unittest.main()
