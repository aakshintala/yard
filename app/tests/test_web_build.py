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

    def test_prebuilt_live_programs_are_copied_without_a_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            (tmp / 'prebuilt').mkdir()
            for name in ('yardd', 'yard', 'app_store'):
                (tmp / 'prebuilt' / name).write_text(name)
            env = dict(os.environ, CARGO='false', YARD_LIVE_PREBUILT=str(tmp / 'prebuilt'))
            script = ROOT / 'app/.config/live-build.py'
            subprocess.run(['python3', str(script), '--locked-target', str(tmp / 'target')], env=env, check=True)
            for to in ('yardd', 'yard', 'examples/app_store'):
                program = tmp / 'target/debug' / to
                self.assertEqual(program.read_text(), Path(to).name)
                self.assertTrue(os.access(program, os.X_OK), to)

    def test_scope(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        scope = workflow.split('        id: scope\n', 1)[1].split('        run: |\n', 1)[1].split('      # The libraries', 1)[0]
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
                # A pull request's `app` job only joins what the other jobs did.
                for job in ('app', 'app-tests'):
                    output.write_text('')
                    env = dict(os.environ, PATH=f'{tmp}:{os.environ["PATH"]}', EVENT=event, FILES=files, GITHUB_OUTPUT=str(output), GITHUB_JOB=job)
                    subprocess.run(['bash', '-e', '-c', scope], env=env, check=True, capture_output=True)
                    code = skip == 'false' and (event == 'push' or job != 'app')
                    self.assertEqual(output.read_text().splitlines(), [f'release={release}', f'skip={skip}', f'code={str(code).lower()}'], (job, files))


    def test_web_step_and_cache_warming(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        web = workflow.split('          start=$(date +%s)\n          if [ "${{ steps.scope.outputs.release }}"', 1)[1]
        web = '          if [ "${{ steps.scope.outputs.release }}"' + web.split('          echo "web:', 1)[0]
        web = '\n'.join(line[10:] for line in web.splitlines())
        app_job = workflow.split('  app:\n', 1)[1].split('  platform-scope:', 1)[0]
        caches = app_job.split('uses: Swatinem/rust-cache@')[1:]
        self.assertEqual(len(caches), 1, 'a second Rust cache would prune the app Cargo home')
        cache = caches[0].split('      - ', 1)[0]
        self.assertIn('workspaces: app', cache)
        self.assertIn('shared-key: app-web-quick', cache)
        self.assertIn("save-if: ${{ github.event_name == 'push' }}", cache)
        live = app_job.split('        id: live-cache\n', 1)[1].split('      - &', 1)[0]
        self.assertIn('uses: actions/cache/restore@', live)
        self.assertIn('path: ${{ runner.temp }}/yard-live', live)
        self.assertIn("hashFiles('yard/Cargo.lock'", live)
        save = app_job.split('uses: actions/cache/save@', 1)[0].rsplit('      - if:', 1)[1]
        self.assertIn("github.event_name == 'push'", save)
        self.assertIn("steps.live-cache.outputs.cache-hit != 'true'", save)
        self.assertIn('path: ${{ runner.temp }}/yard-live', app_job.split('uses: actions/cache/save@', 1)[1].split('      - ', 1)[0])
        staging = app_job.split('      # Save dependencies only:', 1)[1].split('        run: |\n', 1)[1].split('      # An estimate', 1)[0]
        staging = '\n'.join(line[10:] for line in staging.splitlines())
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'app').mkdir()
            (root / 'yard').mkdir()
            (root / 'bin').mkdir()
            cargo = root / 'bin/cargo'
            cargo.write_text('#!/bin/sh\nprintf "%s\\n" "$*" > "$LOG"\n')
            cargo.chmod(0o755)
            for event, hit in [('push', 'false'), ('push', 'true'), ('pull_request', 'false')]:
                target = root / 'app/target/yard-live'
                target.mkdir(parents=True, exist_ok=True)
                (target / 'artifact').write_text('dependency')
                (target / 'run').mkdir()
                log = root / 'log'
                log.unlink(missing_ok=True)
                env = dict(os.environ, PATH=f'{root / "bin"}:{os.environ["PATH"]}', RUNNER_TEMP=str(root / 'runner'), GITHUB_WORKSPACE=str(root), LOG=str(log))
                (root / 'runner').mkdir(exist_ok=True)
                command = staging.replace('${{ github.event_name }}', event).replace('${{ steps.live-cache.outputs.cache-hit }}', hit)
                subprocess.run(['bash', '-e', '-c', command], cwd=root / 'app', env=env, check=True)
                saved = root / 'runner/yard-live'
                self.assertEqual((saved / 'artifact').read_text(), 'dependency')
                self.assertFalse(target.exists())
                self.assertEqual(log.exists(), event == 'push' and hit == 'false')
                if log.exists():
                    self.assertEqual(log.read_text().strip(), 'clean --locked -p yard -p harness')
                    self.assertFalse((saved / 'run').exists())
                subprocess.run(['rm', '-rf', str(saved)], check=True)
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
