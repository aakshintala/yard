#!/usr/bin/env python3
"""Checks web build profiles and the app workflow's change selection without compiling."""
import os
from pathlib import Path
import subprocess
import tomllib
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class WebBuild(unittest.TestCase):
    def test_profiles(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            lock = tomllib.loads((ROOT / 'app/Cargo.lock').read_text())
            version = next(p['version'] for p in lock['package'] if p['name'] == 'wasm-bindgen')
            for name, text in {
                'wasm-bindgen': f'#!/bin/sh\nif [ "$1" = --version ]; then echo wasm-bindgen {version}; else exit 9; fi\n',
                'cargo': '#!/bin/sh\nprintf "%s %s %s\\n" "$CARGO_PROFILE_RELEASE_OPT_LEVEL" "$CARGO_PROFILE_RELEASE_LTO" "$CARGO_PROFILE_RELEASE_CODEGEN_UNITS" > "$PROFILE_FILE"\nexit 8\n',
            }.items():
                (tmp / name).write_text(text)
                (tmp / name).chmod(0o755)
            env = dict(os.environ, PATH=f'{tmp}:{os.environ["PATH"]}', PROFILE_FILE=str(tmp / 'profile'))
            for args, expected in [([], 'z fat 1'), (['--quick'], '0 false 16')]:
                result = subprocess.run([str(ROOT / 'app/build-web.sh'), *args], env=env, capture_output=True)
                self.assertEqual(result.returncode, 8, result.stderr.decode())
                self.assertEqual((tmp / 'profile').read_text().strip(), expected)

    def test_scope(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        scope = workflow.split('      - id: scope\n', 1)[1].split('        run: |\n', 1)[1].split('      # The libraries', 1)[0]
        scope = '\n'.join(line[10:] for line in scope.splitlines())
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            git = tmp / 'git'
            git.write_text('#!/bin/sh\n[ "$FILES" != FAIL ] || exit 1\nprintf "%s\\n" "$FILES"\n')
            git.chmod(0o755)
            for event, files, skip, release in [
                ('pull_request', 'app/src/lib.rs', 'false', 'false'),
                ('pull_request', 'yard/src/lib.rs', 'false', 'false'),
                ('pull_request', 'README.md', 'true', 'true'),
                ('pull_request', 'FAIL', 'false', 'true'),
                ('push', 'app/src/lib.rs', 'false', 'true'),
                *[('pull_request', f, 'false', 'true') for f in ('app/build-web.sh', 'app/Cargo.toml', 'app/Cargo.lock', '.github/workflows/app.yml')],
            ]:
                output = tmp / 'output'
                output.write_text('')
                env = dict(os.environ, PATH=f'{tmp}:{os.environ["PATH"]}', EVENT=event, FILES=files, GITHUB_OUTPUT=str(output))
                subprocess.run(['bash', '-e', '-c', scope], env=env, check=True, capture_output=True)
                self.assertEqual(output.read_text().splitlines(), [f'release={release}', f'skip={skip}'], files)


if __name__ == '__main__':
    unittest.main()
