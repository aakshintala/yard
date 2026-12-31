"""Released-step checks prevent changing history needed to open old stores."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).with_name('released-steps.py')


class ReleasedStepsTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        script = self.root / 'yard/scripts/released-steps.py'
        script.parent.mkdir(parents=True)
        shutil.copy(SCRIPT, script)
        self.script = script
        self.dir = self.root / 'yard/store/src/store/migrations'
        self.dir.mkdir(parents=True)
        self.manifest = self.dir / 'released.txt'
        self.manifest.write_text('# released\n')
        self.file = self.dir / '0000_baseline.sql'
        self.file.write_text('one\n')
        self.git('init', '-q')
        self.git('config', 'user.name', 'Test')
        self.git('config', 'user.email', 'test@example.invalid')

    def git(self, *args):
        return subprocess.run(['git', '-C', str(self.root), *args], check=True, capture_output=True, text=True).stdout

    def invoke(self, *args, ci=False):
        env = dict(os.environ, CI='true') if ci else {k: v for k, v in os.environ.items() if k != 'CI'}
        return subprocess.run(['python3', str(self.script), *args], env=env, capture_output=True, text=True)

    def commit_tag(self):
        self.git('add', '.')
        self.git('commit', '-qm', 'release')
        self.git('tag', 'v1.0.0')

    def test_missing_edited_deleted_and_repaired(self):
        self.assertEqual(self.invoke('add', '1.0.0').returncode, 0)
        first = self.manifest.read_text()
        self.commit_tag()
        self.file.unlink()
        self.assertNotEqual(self.invoke().returncode, 0)
        self.manifest.write_text('# released\n')
        self.assertIn('gone or edited', self.invoke().stderr)
        self.manifest.write_text(first)
        self.file.write_text('two\n')
        self.assertNotEqual(self.invoke().returncode, 0)
        old = '2c8b08da5ce60398e1f19af0e5dccc744df274b826abe585eaba68c525434806'
        new = '27dd8ed44a83ff94d557f9fd0412ed5a8cbca69ea04922d88c01184a07300a5a'
        self.manifest.write_text(first + f'1.0.1 migrations/0000_baseline.sql {new}\n')
        self.assertIn('previous checksum', self.invoke().stderr)
        self.manifest.write_text(first + f'1.0.1 migrations/0000_baseline.sql {new} replaces={old} fixes an unopenable store\n')
        self.assertEqual(self.invoke().returncode, 0)
        self.manifest.write_text(self.manifest.read_text().replace('1.0.0', '1.0.1', 1))
        self.assertIn('gone or edited', self.invoke().stderr)

    def test_no_tags_and_unreadable_ci_tags(self):
        self.assertIn('skipped', self.invoke().stdout)
        result = self.invoke(ci=True)
        self.assertEqual(result.returncode, 0)
        self.assertIn('no final tag', result.stdout)
        self.git('add', '.')
        self.git('commit', '-qm', 'candidate')
        self.git('tag', 'v1.0.0-rc.1')
        self.assertIn('no final tag', self.invoke(ci=True).stdout)
        (self.root / '.git/shallow').write_text(self.git('rev-parse', 'HEAD'))
        self.assertNotEqual(self.invoke(ci=True).returncode, 0)


if __name__ == '__main__':
    unittest.main()
