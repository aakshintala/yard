"""Owner-account Fiber chief: no real Fiber session or yard service is started."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).parent


class FiberChiefTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        self.bin = root / 'bin'
        self.bin.mkdir()
        self.log = root / 'calls'
        fiber = self.bin / 'fiber'
        fiber.write_text('''#!/usr/bin/env python3
import json, os, sys
with open(os.environ['CALLS'], 'a') as f: f.write(json.dumps(sys.argv[1:]) + '\\n')
if sys.argv[1] == 'doctor': sys.exit(int(os.environ.get('FAIL_DOCTOR', '0')))
if sys.argv[1:3] == ['ask', '--resume'] and os.environ.get('MISSING'): sys.exit(1)
if sys.argv[1] == 'ask' and '--resume' not in sys.argv:
 print(json.dumps({'session_id': 's_test123', 'type': 'session_started'}))
 sys.exit(int(os.environ.get('FAIL_ASK', '0')))
''')
        fiber.chmod(0o755)
        yard = self.bin / 'yard'
        yard.write_text('#!/bin/sh\n[ "$1" = status ] || exit 2\nexit "${FAIL_YARD:-0}"\n')
        yard.chmod(0o755)
        self.env = {**os.environ, 'PATH': str(self.bin) + ':/usr/bin:/bin',
                    'XDG_STATE_HOME': str(root / 'state'), 'CALLS': str(self.log)}
        self.session = root / 'state/yard-fiber-chief/session'

    def run_chief(self, mode):
        return subprocess.run(['python3', str(HERE / 'fiber-chief'), mode],
                              env=self.env, text=True, capture_output=True)

    def calls(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def test_first_start_attach_and_boot_resume(self):
        result = self.run_chief('start')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.session.read_text(), 's_test123\n')
        self.assertEqual(self.session.stat().st_mode & 0o777, 0o600)
        result = self.run_chief('attach')
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.run_chief('boot')
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.calls()
        self.assertEqual(calls[1], ['ask', 'Read chief-instructions.md in this workspace and follow it.'])
        self.assertEqual(calls[3], ['resume', 's_test123'])
        self.assertEqual(calls[5], ['ask', '--resume', 's_test123',
                                    'The host restarted. Read chief-instructions.md and continue under its rules.'])
        self.assertEqual(self.run_chief('start').returncode, 0)
        self.assertEqual(self.calls()[-1], ['resume', 's_test123'])

    def test_missing_chat_is_not_replaced(self):
        self.assertEqual(self.run_chief('start').returncode, 0)
        self.env['MISSING'] = '1'
        result = self.run_chief('boot')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('session ID was kept', result.stderr)
        self.assertEqual(self.session.read_text(), 's_test123\n')
        self.assertEqual(len([c for c in self.calls() if c[0] == 'ask']), 2)

    def test_boot_waits_when_yardd_is_unavailable(self):
        self.assertEqual(self.run_chief('start').returncode, 0)
        before = self.calls()
        self.env['FAIL_YARD'] = '1'
        result = self.run_chief('boot')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('yardd is not ready', result.stderr)
        self.assertEqual(self.calls()[len(before):], [['doctor']])
        self.assertEqual(self.session.read_text(), 's_test123\n')

    def test_failed_first_turn_keeps_its_id(self):
        self.env['FAIL_ASK'] = '1'
        result = self.run_chief('start')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.session.read_text(), 's_test123\n')
        self.env.pop('FAIL_ASK')
        self.assertEqual(self.run_chief('start').returncode, 0)
        self.assertEqual(self.calls()[-1], ['resume', 's_test123'])

    def test_failed_login_and_boot_without_session_do_not_start(self):
        self.env['FAIL_DOCTOR'] = '1'
        result = self.run_chief('start')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('not ready', result.stderr)
        self.assertFalse(self.session.exists())
        self.env.pop('FAIL_DOCTOR')
        self.assertNotEqual(self.run_chief('boot').returncode, 0)
        self.assertFalse(self.session.exists())
        self.assertFalse(any(c[0] == 'ask' for c in self.calls()))


if __name__ == '__main__':
    unittest.main()
