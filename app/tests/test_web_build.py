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
                ('pull_request', 'app/src/lib.rs\napp/Cargo.toml', 'false', 'true'),
                ('pull_request', 'app/build-web.sh.bak\napp/sub/Cargo.toml', 'false', 'false'),
                ('pull_request', 'yard/src/lib.rs', 'false', 'false'),
                ('pull_request', 'README.md', 'true', 'true'),
                ('pull_request', 'yard/docs/journeys.md\nAGENTS.md', 'true', 'true'),
                ('pull_request', 'yard/docs/design/app.md', 'false', 'false'),
                ('pull_request', 'yard/docs/design/settings.md', 'false', 'false'),
                ('pull_request', 'yard/docs/journeys.md\nyard/src/main.rs', 'false', 'false'),
                ('pull_request', 'README.md\n.github/workflows/yard.yml', 'false', 'false'),
                ('pull_request', 'yard/briefs/cards.md', 'false', 'false'),
                ('pull_request', 'yard/console/fixtures/threads/10.json', 'false', 'false'),
                ('pull_request', '', 'false', 'true'),
                ('pull_request', 'FAIL', 'false', 'true'),
                ('push', 'app/src/lib.rs', 'false', 'true'),
                *[('pull_request', f, 'false', 'true') for f in ('app/build-web.sh', 'app/Cargo.toml', 'app/Cargo.lock', '.github/workflows/app.yml')],
            ]:
                output = tmp / 'output'
                output.write_text('')
                env = dict(os.environ, PATH=f'{tmp}:{os.environ["PATH"]}', EVENT=event, FILES=files, GITHUB_OUTPUT=str(output))
                subprocess.run(['bash', '-e', '-c', scope], env=env, check=True, capture_output=True)
                self.assertEqual(output.read_text().splitlines(), [f'release={release}', f'skip={skip}'], files)


    def test_web_step_and_cache_warming(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        web = workflow.split('          start=$(date +%s)\n          if [ "${{ steps.scope.outputs.release }}"', 1)[1]
        web = '          if [ "${{ steps.scope.outputs.release }}"' + web.split('          echo "web:', 1)[0]
        web = '\n'.join(line[10:] for line in web.splitlines())
        app_job = workflow.split('  app:\n', 1)[1].split('  platform-scope:', 1)[0]
        caches = app_job.split('uses: Swatinem/rust-cache@')[1:]
        cache = caches[0].split('      - ', 1)[0]
        live_cache = caches[1].split('      - ', 1)[0]
        self.assertIn('workspaces: app', cache)
        self.assertIn('key: web-quick', cache)
        self.assertIn('workspaces: yard -> ../app/target/yard-live', live_cache)
        self.assertIn('key: app-live-v1', live_cache)
        for entry in (cache, live_cache):
            self.assertIn("save-if: ${{ github.event_name == 'push' }}", entry)
        warm = workflow.split('# Keep the quick profile separate', 1)[1].split('# A skipped job', 1)[0]
        self.assertIn("github.event_name == 'push'", warm)
        self.assertIn('CARGO_TARGET_DIR=target/quick ./build-web.sh --quick', warm)
        self.assertIn('du -sh target/quick', warm)
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            for name, body in {
                'build-web.sh': 'printf "build:%s target:%s\\n" "$*" "${CARGO_TARGET_DIR:-default}" >> "$LOG"',
                'node': 'printf "node:%s chrome:%s\\n" "$*" "$CHROME" >> "$LOG"',
            }.items():
                script = tmp / name
                script.write_text('#!/bin/sh\n' + body + '\n')
                script.chmod(0o755)
            for value, expected in [
                ('true', 'build:out/web target:default'),
                ('false', 'build:--quick out/web target:target/quick'),
                ('', 'build:out/web target:default'),
            ]:
                log = tmp / 'log'
                log.write_text('')
                env = dict(os.environ, PATH=f'{tmp}:{os.environ["PATH"]}', RUNNER_TEMP='out', LOG=str(log))
                env.pop('CARGO_TARGET_DIR', None)
                command = web.replace('${{ steps.scope.outputs.release }}', value)
                subprocess.run(['bash', '-e', '-c', command], cwd=tmp, env=env, check=True)
                self.assertEqual(log.read_text().splitlines(), [expected, 'node:web-test.mjs out/web chrome:google-chrome'])


if __name__ == '__main__':
    unittest.main()
