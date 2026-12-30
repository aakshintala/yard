"""Chief's terminal entry point, with a stand-in Claude and no yard daemon."""
import fcntl
import os
import socket
import threading
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).parent


class ChiefSessionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in ('var/lib/yard-chief/.config/yard-chief', 'var/lib/yard-desk',
                     'usr/local/libexec/yard', 'bin'):
            (self.root / name).mkdir(parents=True)
        target = self.root / 'usr/local/libexec/yard/chief-session'
        target.write_bytes((HERE / 'chief-session').read_bytes())
        target.chmod(0o755)
        self.log = self.root / 'tool-log'
        for name, body in {
            'sudo': 'shift 2; exec "$@"',
            'claude': 'echo "$*" >> "$TOOL_LOG"; [ "$*" != "auth status" ] || [ "${FAIL_STATUS:-0}" != 1 ]',
        }.items():
            program = self.root / 'bin' / name
            program.write_text('#!/bin/sh\n' + body + '\n')
            program.chmod(0o755)
        self.env = {**os.environ, 'YARD_SETUP_TEST_ROOT': str(self.root),
                    'PATH': f'{self.root}/bin:/usr/bin:/bin', 'TOOL_LOG': str(self.log)}

    def run_chief(self, *args):
        return subprocess.run(['sh', str(HERE / 'yard-chief'), *args],
                              env=self.env, text=True, capture_output=True)

    def test_first_start_resume_and_new_without_yard(self):
        address = str(self.root / 'yardd.sock')
        daemon = socket.socket(socket.AF_UNIX)
        daemon.bind(address)
        daemon.listen()
        daemon.settimeout(0.1)
        stop = threading.Event()

        def answer():
            while not stop.is_set():
                try:
                    conn, _ = daemon.accept()
                except TimeoutError:
                    continue
                with conn:
                    conn.sendall(b'answering')

        thread = threading.Thread(target=answer)
        thread.start()
        try:
            with socket.socket(socket.AF_UNIX) as client:
                client.connect(address)
                self.assertEqual(client.recv(32), b'answering')
            result = self.run_chief()
            self.assertEqual(result.returncode, 0, result.stderr)
        finally:
            stop.set()
            thread.join()
            daemon.close()
        for args in ((), ('--new',)):
            result = self.run_chief(*args)
            self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.log.read_text().splitlines()
        start = calls[1].split()
        resume = calls[3].split()
        fresh = calls[5].split()
        self.assertEqual(start[0], '--session-id')
        self.assertEqual(resume, ['--resume', start[1]])
        self.assertEqual(fresh[0], '--session-id')
        self.assertNotEqual(fresh[1], start[1])
        self.assertIn('yard-setup status', calls[1])

    def test_login_is_confirmed_only_when_the_status_check_passes(self):
        result = self.run_chief('--login')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Logged in.', result.stdout)
        self.assertEqual(self.log.read_text().splitlines(), ['auth login', 'auth status'])
        self.env['FAIL_STATUS'] = '1'
        result = self.run_chief('--login')
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn('Logged in.', result.stdout)

    def test_low_disk_warns_before_starting_chat(self):
        df = self.root / 'bin/df'
        df.write_text('#!/bin/sh\nprintf "Filesystem 1024-blocks Used Available Capacity Mounted\\n/dev/fake 600000 200000 400000 34%% /\\n"\n')
        df.chmod(0o755)
        result = self.run_chief()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('disk is full', result.stdout)
        self.assertIn('sudo rm /var/lib/yard-setup/spare', result.stdout)
        self.assertIn('--session-id', self.log.read_text())

    def test_failed_resume_starts_a_new_conversation(self):
        first = self.run_chief()
        self.assertEqual(first.returncode, 0, first.stderr)
        claude = self.root / 'bin/claude'
        claude.write_text('#!/bin/sh\necho "$*" >> "$TOOL_LOG"\n[ "$1" != --resume ]\n')
        claude.chmod(0o755)
        result = self.run_chief()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Could not resume', result.stderr)
        calls = self.log.read_text().splitlines()
        old = calls[1].split()[1]
        self.assertEqual(calls[3], f'--resume {old}')
        self.assertEqual(calls[4].split()[0], '--session-id')
        self.assertNotEqual(calls[4].split()[1], old)
        self.assertEqual((self.root / 'var/lib/yard-chief/.config/yard-chief/session').read_text().strip(),
                         calls[4].split()[1])

    def test_second_chat_is_refused(self):
        lock = self.root / 'var/lib/yard-chief/.config/yard-chief/lock'
        with lock.open('w') as held:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            result = self.run_chief()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('open already', result.stderr)
        self.assertFalse(self.log.exists())


if __name__ == '__main__':
    unittest.main()
