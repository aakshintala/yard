#!/usr/bin/env python3
"""Checks web build profiles and the app workflow's change selection without compiling."""
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class WebBuild(unittest.TestCase):
    def test_ci_nextest_stops_overlong_tests(self):
        # A hung test must not make a broken check appear to pass.
        for workspace in ('yard', 'app'):
            with self.subTest(workspace=workspace):
                config = tomllib.loads((ROOT / workspace / '.config/nextest.toml').read_text())
                ci = config['profile']['ci']
                self.assertEqual(ci['slow-timeout'], {'period': '60s', 'terminate-after': 5})
                self.assertFalse(ci['fail-fast'])
                self.assertEqual(ci['junit']['path'], 'junit.xml')

    def test_live_build_does_not_block_other_tests(self):
        config = tomllib.loads((ROOT / 'app/.config/nextest.toml').read_text())
        self.assertNotIn('scripts', config['profile']['ci'])
        group = config['test-groups']['live-build']
        self.assertEqual(group['max-threads'], 1)
        overrides = config['profile']['ci']['overrides']
        live_overrides = [o for o in overrides if o.get('test-group') == 'live-build']
        self.assertEqual(len(live_overrides), 1)
        live = live_overrides[0]
        self.assertIn('test(/^live_tests::/)', live['filter'])
        self.assertIn('test(/^qa::tests::/)', live['filter'])
        self.assertIn('test(/^the_bundle_names_its_icon_and_holds_it$/)', live['filter'])
        self.assertIn('test(/^the_mac_bundle_holds_a_dark_icon$/)', live['filter'])
        self.assertEqual(live['priority'], 100)
        # Neither CI suite may put a cold yard build inside a test's timeout.
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        for job in (workflow.split('  app-tests:\n', 1)[1].split('  app:\n', 1)[0],
                    re.split(r'\n  [\w-]+:', workflow.split('  platform:\n', 1)[1], maxsplit=1)[0]):
            steps = re.split(r'\n(?=      - )', job)
            build = next(i for i, step in enumerate(steps) if 'run: time python3 .config/live-build.py' in step)
            suite = next(i for i, step in enumerate(steps) if 'cargo nextest run ' in step)
            self.assertLess(build, suite)
            if 'matrix.part' in steps[build]:
                self.assertIn('matrix.part == 4', steps[build])

    def test_parts_select_live_and_three_non_live_hashes(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        job = workflow.split('  app-tests:\n', 1)[1].split('  app:\n', 1)[0]
        step = next(step for step in re.split(r'\n(?=      - )', job) if 'cargo nextest run ' in step)
        script = step.split('        run: |\n', 1)[1].split('\n      #', 1)[0]
        script = '\n'.join(line[10:] for line in script.splitlines())
        config = tomllib.loads((ROOT / 'app/.config/nextest.toml').read_text())
        live = next(o['filter'] for o in config['profile']['ci']['overrides'] if o.get('test-group') == 'live-build')
        quarantine = subprocess.check_output(['bash', '../yard/scripts/quarantine-skips.sh', 'app', '--nextest'], cwd=ROOT / 'app', text=True).strip()
        with tempfile.TemporaryDirectory() as tmp:
            cargo = Path(tmp) / 'cargo'
            cargo.write_text('#!/usr/bin/env python3\nimport json,os,sys\nopen(os.environ["ARGS"],"w").write(json.dumps(sys.argv[1:]))\n')
            cargo.chmod(0o755)
            env = dict(os.environ, PATH=f'{tmp}:{os.environ["PATH"]}', RUNNER_TEMP=tmp, ARGS=f'{tmp}/args')
            for part in range(1, 5):
                subprocess.run(['bash', '-e', '-c', script.replace('${{ matrix.part }}', str(part))], cwd=ROOT / 'app', env=env, check=True)
                args = json.loads(Path(env['ARGS']).read_text())
                self.assertEqual(args[args.index('-E') + 1], f'({quarantine}) & ' + (f'({live})' if part == 4 else f'!({live})'))
                self.assertNotIn('--locked', args)  # nextest forbids it with --archive-file
                if part == 4:
                    self.assertNotIn('--partition', args)
                else:
                    self.assertEqual(args[args.index('--partition') + 1], f'hash:{part}/3')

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
        scope = workflow.split('      - &app_scope\n        id: scope\n', 1)[1].split('        run: |\n', 1)[1].split('      # The libraries', 1)[0]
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
        app_job = workflow.split('  app-build:\n', 1)[1].split('  app-tests:', 1)[0]
        caches = app_job.split('uses: Swatinem/rust-cache@')[1:]
        self.assertEqual(len(caches), 1)
        cache = caches[0].split('      - ', 1)[0]
        self.assertIn('workspaces: app', cache)
        self.assertIn('key: web-quick', cache)
        self.assertIn("save-if: ${{ github.event_name == 'push' }}", cache)
        app_job = workflow.split('  app-tests:\n', 1)[1].split('  app:\n', 1)[0]
        live = app_job.split('      - id: live-cache\n', 1)[1].split('      - if:', 1)[0]
        self.assertIn('uses: actions/cache/restore@', live)
        self.assertIn('path: ${{ runner.temp }}/yard-live', live)
        self.assertIn("hashFiles('yard/Cargo.lock'", live)
        save = app_job.split('uses: actions/cache/save@', 1)[0].rsplit('      - if:', 1)[1]
        self.assertIn("github.event_name == 'push'", save)
        self.assertIn("steps.live-cache.outputs.cache-hit != 'true'", save)
        self.assertIn('path: ${{ runner.temp }}/yard-live', app_job.split('uses: actions/cache/save@', 1)[1].split('      - ', 1)[0])
        staging = app_job.split('      # Save dependencies only;', 1)[1].split('        run: |\n', 1)[1].split('      - if:', 1)[0]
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
                    self.assertEqual(log.read_text().strip(), 'clean --locked -p yard -p harness -p yard-values')
                    self.assertFalse((saved / 'run').exists())
                subprocess.run(['rm', '-rf', str(saved)], check=True)
        warm = workflow.split('# Keep the quick profile separate', 1)[1].split('  app-build:', 1)[0]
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

    def test_web_artifact(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        app_job = workflow.split('  app-lint:\n', 1)[1].split('  app-build:', 1)[0]
        steps = re.split(r'\n(?=      - )', app_job)
        web = next(i for i, step in enumerate(steps) if 'node web-test.mjs' in step)
        # The upload is the step right after the web test, so it runs only when that test passed.
        upload = steps[web + 1].splitlines()
        self.assertEqual(upload[:7], [
            "      - if: ${{ github.event_name == 'push' && steps.scope.outputs.skip != 'true' }}",
            '        uses: actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7.0.2',
            '        with:',
            '          name: yard-release-web',
            '          path: ${{ runner.temp }}/web',
            '          retention-days: 30',
            '          if-no-files-found: error',
        ])
        self.assertEqual(workflow.count('name: yard-release-web'), 1)
        self.assertNotIn('cargo test', app_job)
        bundle = steps[web + 2].splitlines()
        self.assertEqual(bundle[:8], [
            "      - if: steps.scope.outputs.skip != 'true'",
            '        uses: actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7.0.2',
            '        with:',
            '          name: app-web-bundle',
            '          path: ${{ runner.temp }}/web',
            '          retention-days: 1',
            '          overwrite: true',
            '          if-no-files-found: error',
        ])

    def test_web_job_reuses_archive_and_live_cache(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        job = workflow.split('  app-web:\n', 1)[1].split('  app:\n', 1)[0]
        parts = workflow.split('  app-tests:\n', 1)[1].split('  app-web:\n', 1)[0]
        self.assertIn('needs: [app-build, app-lint]', job)
        self.assertIn('if: ${{ always() }}', job)
        self.assertIn('timeout-minutes: 20', job)
        for shared in ('*app_checkout', '*app_scope', '*app_nextest'):
            self.assertIn(shared, job)
        for name in ('app-tests-archive', 'app-web-bundle'):
            self.assertIn(f'name: {name}', job)
        key = next(line.strip() for line in parts.splitlines() if 'key: live-v2-' in line)
        self.assertIn(key, job)
        self.assertIn('actions/cache/restore@', job)
        self.assertNotIn('actions/cache/save@', job)
        self.assertIn('mv "$RUNNER_TEMP/yard-live" target/yard-live', job)
        self.assertIn('CHROME: google-chrome', job)
        self.assertIn('YARD_WEB_DIR: ${{ runner.temp }}/web', job)
        self.assertLess(job.index('python3 .config/live-build.py'), job.index('cargo nextest run'))
        self.assertIn("--run-ignored only -E 'test(=live_tests::web_bundle_from_yardd)'", job)
        self.assertIn('--archive-file "$RUNNER_TEMP/archive/app-tests.tar.zst" --extract-to . --extract-overwrite', job)
        self.assertNotIn('cargo test', job)
        self.assertNotIn('--no-tests', job)
        aggregate = workflow.split('  app:\n', 1)[1].split('  platform-scope:', 1)[0]
        self.assertIn('needs: [app-build, app-tests, app-lint, app-web]', aggregate)


if __name__ == '__main__':
    unittest.main()
