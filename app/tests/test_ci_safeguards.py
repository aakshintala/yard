#!/usr/bin/env python3
"""Checks app CI and test-profile safeguards without compiling."""
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


class CiSafeguards(unittest.TestCase):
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

    def test_scope(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        scope = workflow.split('      - &app_scope\n        id: scope\n', 1)[1].split('        run: |\n', 1)[1].split('      # The libraries', 1)[0]
        scope = '\n'.join(line[10:] for line in scope.splitlines())
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            git = tmp / 'git'
            git.write_text('#!/bin/sh\n[ "$FILES" != FAIL ] || exit 1\nprintf "%s\\n" "$FILES"\n')
            git.chmod(0o755)
            for event, files, skip, _release in [
                ('pull_request', 'app/src/lib.rs', 'false', 'false'),
                ('pull_request', 'app/src/lib.rs\napp/Cargo.toml', 'false', 'true'),
                ('pull_request', 'app/example.bak\napp/sub/Cargo.toml', 'false', 'false'),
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
                *[('pull_request', f, 'false', 'true') for f in ('app/Cargo.toml', 'app/Cargo.lock', '.github/workflows/app.yml')],
            ]:
                output = tmp / 'output'
                output.write_text('')
                env = dict(os.environ, PATH=f'{tmp}:{os.environ["PATH"]}', EVENT=event, FILES=files, GITHUB_OUTPUT=str(output))
                subprocess.run(['bash', '-e', '-c', scope], env=env, check=True, capture_output=True)
                self.assertIn(f'skip={skip}', output.read_text().splitlines(), files)


    def test_app_build_cache(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
        app_job = workflow.split('  app-build:\n', 1)[1].split('  app-tests:', 1)[0]
        caches = app_job.split('uses: Swatinem/rust-cache@')[1:]
        self.assertEqual(len(caches), 1)
        cache = caches[0].split('      - ', 1)[0]
        self.assertIn('workspaces: app', cache)
        self.assertIn("save-if: ${{ github.event_name == 'push' }}", cache)

    def test_live_cache(self):
        workflow = (ROOT / '.github/workflows/app.yml').read_text()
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

if __name__ == '__main__':
    unittest.main()
