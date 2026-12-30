import hashlib
import io
import os
import shutil
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

DEPLOY = Path(__file__).resolve().parent
SETUP = DEPLOY / 'setup-check-machine.sh'
PREPARE = DEPLOY / 'prepare-check.sh'
RUN = DEPLOY / 'run-check.sh'
WIP_REF = 'refs/yard/wip/t-2684'
# Computed before any test changes HOME, so cargo and rustup keep finding
# the real toolchain.
REAL_HOME = Path(os.path.expanduser('~'))
TOOLCHAIN_ENV = {
    'RUSTUP_HOME': os.environ.get('RUSTUP_HOME', str(REAL_HOME / '.rustup')),
    'CARGO_HOME': os.environ.get('CARGO_HOME', str(REAL_HOME / '.cargo')),
}
GIT_IDENTITY = {
    'GIT_AUTHOR_NAME': 'test', 'GIT_AUTHOR_EMAIL': 'test@example.invalid',
    'GIT_COMMITTER_NAME': 'test', 'GIT_COMMITTER_EMAIL': 'test@example.invalid',
}


def git(cwd, *args):
    out = subprocess.run(
        ['git', '-c', 'commit.gpgsign=false', '-C', str(cwd), *args],
        check=True, capture_output=True, text=True,
        env={**os.environ, **GIT_IDENTITY})
    return out.stdout.strip()


def make_repo(path, toolchain=False):
    """A small crate with two commits; returns (base sha, head sha)."""
    path.mkdir(parents=True)
    git(path, 'init', '-q', '-b', 'main')
    (path / 'Cargo.toml').write_text(
        '[package]\nname = "fakecrate"\nversion = "0.1.0"\nedition = "2021"\n')
    (path / 'src').mkdir()
    (path / 'src' / 'lib.rs').write_text('pub fn f() {}\n')
    (path / '.gitignore').write_text('ignored.txt\n')
    # No dependencies, so this needs no network; it runs before any
    # rust-toolchain file exists, so the proxy does not install anything.
    subprocess.run(['cargo', 'generate-lockfile', '--manifest-path', str(path / 'Cargo.toml')],
                   check=True, capture_output=True)
    if toolchain:
        (path / 'rust-toolchain.toml').write_text('[toolchain]\nchannel = "1.99.0"\n')
    git(path, 'add', '-A')
    git(path, 'commit', '-q', '-m', 'base')
    base = git(path, 'rev-parse', 'HEAD')
    (path / 'README').write_text('second\n')
    git(path, 'add', '-A')
    git(path, 'commit', '-q', '-m', 'wip')
    head = git(path, 'rev-parse', 'HEAD')
    return base, head


DF_STUB = '''#!/bin/sh
# Stand-in for df: free space depends on the build dir and cargo's downloads.
free=100
if [ -n "$DF_BYTES" ]; then
  free_bytes=$DF_BYTES
else
  case "$DF_MODE" in
  enough) free=100 ;;
  build) if [ -d "$HOME/build" ]; then free=1; fi ;;
  downloads) if [ -d "$HOME/build" ] || [ -d "$HOME/.cargo/registry" ]; then free=1; fi ;;
  hopeless) free=1 ;;
  esac
  free_bytes=$((free * 1000000000))
fi
printf 'Filesystem 1-blocks Used Available Capacity Mounted\\n'
printf 'stub 1 1 %s 1%% /\\n' "$free_bytes"
'''


def seed_home(home, src):
    """Leftovers from an earlier check, plus what must survive."""
    (home / '.cargo' / 'bin').mkdir(parents=True)
    (home / '.cargo' / 'bin' / 'keep-tool').write_text('tool')
    (home / '.cargo' / 'registry' / 'cache').mkdir(parents=True)
    (home / '.cargo' / 'registry' / 'cache' / 'dep.crate').write_text('dep')
    (home / '.cargo' / 'config.toml').write_text('[build]\ntarget-dir = "/elsewhere"\n')
    (home / '.rustup').mkdir()
    (home / '.rustup' / 'keep').write_text('kept')
    (home / 'build').mkdir()
    (home / 'build' / 'dep-file').write_text('dep')
    (home / '.cache' / 'junk').parent.mkdir()
    (home / '.cache' / 'junk').write_text('junk')
    (home / 'tmp').mkdir()
    (home / 'tmp' / 'junk').write_text('junk')
    (home / '.gitconfig').write_text(
        '[core]\n\thooksPath = /nonexistent\n'
        f'[url "/nonexistent/"]\n\tinsteadOf = {src}\n')
    old = home / 'checkout'
    subprocess.run(['git', 'clone', '-q', str(src), str(old)], check=True)
    (old / 'dirty.txt').write_text('dirty')
    (old / 'ignored.txt').write_text('ignored')
    hook = old / '.git' / 'hooks' / 'post-checkout'
    hook.write_text('#!/bin/sh\necho hook\n')
    hook.chmod(0o755)


class PrepareTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='check-prep-'))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.src = self.tmp / 'src'
        self.base, self.head = make_repo(self.src)
        git(self.src, 'update-ref', WIP_REF, self.head)
        self.home = self.tmp / 'home'
        self.home.mkdir()
        seed_home(self.home, self.src)
        self.scratch = self.tmp / 'scratch'
        self.scratch.mkdir()
        (self.scratch / 'junk').write_text('junk')
        self.df = self.tmp / 'df'
        self.df.write_text(DF_STUB)
        self.df.chmod(0o755)
        # A real rustup proxy in the location setup installs it. Preparation
        # must find it even when a non-login caller has only the system PATH.
        (self.home / '.cargo' / 'bin' / 'cargo').symlink_to(
            Path(TOOLCHAIN_ENV['CARGO_HOME']) / 'bin' / 'cargo')

    def prepare(self, sha, df_mode, need='50', df_bytes=''):
        env = {**os.environ, **TOOLCHAIN_ENV,
               'PATH': '/usr/bin:/bin',
               'HOME': str(self.home), 'TMPDIR': str(self.scratch),
               'YARD_CHECK_ALLOW_ANY_USER': '1',
               'YARD_CHECK_DF': str(self.df), 'DF_MODE': df_mode,
               'DF_BYTES': df_bytes}
        return subprocess.run(
            ['bash', str(PREPARE), str(self.src), WIP_REF, sha, self.base, need],
            env=env, capture_output=True, text=True)

    def test_fresh_checkout_at_saved_commit_and_leftovers_gone(self):
        r = self.prepare(self.head, 'enough')
        self.assertEqual(r.returncode, 0, r.stderr)
        checkout = self.home / 'checkout'
        self.assertEqual(git(checkout, 'rev-parse', 'HEAD'), self.head)
        detached = subprocess.run(['git', '-C', str(checkout), 'symbolic-ref', '-q', 'HEAD'])
        self.assertNotEqual(detached.returncode, 0, 'checkout should be detached')
        self.assertEqual(git(checkout, 'status', '--porcelain'), '')
        self.assertEqual(git(checkout, 'rev-parse', 'refs/remotes/origin/main'), self.base)
        # Dirty, ignored and hook files from the old checkout are gone.
        self.assertFalse((checkout / 'dirty.txt').exists())
        self.assertFalse((checkout / 'ignored.txt').exists())
        self.assertFalse((checkout / '.git' / 'hooks' / 'post-checkout').exists())
        # Home leftovers and the temp dir are gone.
        self.assertFalse((self.home / '.gitconfig').exists())
        self.assertFalse((self.home / '.cache').exists())
        self.assertFalse((self.home / 'tmp').exists())
        self.assertFalse((self.home / '.cargo' / 'config.toml').exists())
        self.assertFalse((self.scratch / 'junk').exists())
        # Kept: rustup, cargo's bin and downloads, and the build dir.
        self.assertTrue((self.home / '.rustup' / 'keep').exists())
        self.assertTrue((self.home / '.cargo' / 'bin' / 'keep-tool').exists())
        self.assertTrue((self.home / '.cargo' / 'registry' / 'cache' / 'dep.crate').exists())
        self.assertTrue((self.home / 'build' / 'dep-file').exists())

    def test_wrong_sha_refused_and_nothing_removed(self):
        r = self.prepare(self.base, 'enough')
        self.assertNotEqual(r.returncode, 0)
        self.assertIn('refusing', r.stderr)
        self.assertTrue((self.home / '.gitconfig').exists())
        self.assertTrue((self.home / 'checkout' / 'dirty.txt').exists())

    def test_short_space_removes_build_dir_only_when_enough(self):
        r = self.prepare(self.head, 'build')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse((self.home / 'build').exists())
        self.assertTrue((self.home / '.cargo' / 'registry' / 'cache' / 'dep.crate').exists())

    def test_short_space_after_build_removes_downloads_too(self):
        r = self.prepare(self.head, 'downloads')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse((self.home / 'build').exists())
        self.assertFalse((self.home / '.cargo' / 'registry').exists())
        self.assertTrue((self.home / '.rustup' / 'keep').exists())
        self.assertTrue((self.home / '.cargo' / 'bin' / 'keep-tool').exists())

    def test_exact_amount_free_keeps_everything(self):
        r = self.prepare(self.head, 'enough', need='31.4', df_bytes='31400000000')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue((self.home / 'build' / 'dep-file').exists())
        self.assertTrue((self.home / '.cargo' / 'registry' / 'cache' / 'dep.crate').exists())

    def test_just_under_amount_is_short_not_rounded_up(self):
        # 31.36 GB shows as 31.4 to one decimal; it must still count as short.
        r = self.prepare(self.head, 'enough', need='31.4', df_bytes='31360000000')
        self.assertEqual(r.returncode, 75, r.stderr)
        self.assertFalse((self.home / 'build').exists())
        self.assertFalse((self.home / '.cargo' / 'registry').exists())

    def test_still_short_exits_75(self):
        r = self.prepare(self.head, 'hopeless')
        self.assertEqual(r.returncode, 75, r.stderr)
        self.assertIn('still short', r.stderr)
        self.assertFalse((self.home / 'build').exists())
        self.assertFalse((self.home / '.cargo' / 'registry').exists())


class SetupTests(unittest.TestCase):
    STEPS = ['apt', 'shellcheck', 'lane-user', 'rustup', 'nextest',
             'checkout', 'toolchain', 'fetch', 'fiber']
    FORBIDDEN_ON_SECOND_RUN = ['apt-get install', 'curl ', 'useradd', 'rustup-init',
                               'toolchain install', 'git clone', 'cargo fetch',
                               'cargo build', 'worktree add']

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='check-setup-'))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.src = self.tmp / 'src'
        _, self.fiber = make_repo(self.src, toolchain=True)
        self.bin = self.tmp / 'bin'
        self.bin.mkdir()
        self.state = self.tmp / 'state'
        self.state.mkdir()
        self.fix = self.tmp / 'fixtures'
        self.fix.mkdir()
        self.root = self.tmp / 'root'
        self.root.mkdir()
        stub = self.bin / 'fakecmd'
        stub.write_text(FAKE_CMD)
        stub.chmod(0o755)
        for name in ['dpkg', 'apt-get', 'id', 'useradd', 'runuser', 'curl', 'cargo', 'rustup']:
            os.symlink(stub, self.bin / name)
        self.rustup_stub = self.bin / 'rustup'
        sc = b'#!/bin/sh\necho "ShellCheck - shell script analysis tool"\necho "version: 0.11.0"\n'
        nx = b'#!/bin/sh\necho "cargo-nextest 0.9.152"\n'
        self.sc_sha = self._archive(self.fix / 'shellcheck.tar.xz', 'w:xz',
                                    'shellcheck-v0.11.0/shellcheck', sc)
        self.nx_sha = self._archive(self.fix / 'nextest.tar.gz', 'w:gz', 'cargo-nextest', nx)
        rustup_init = self.fix / 'rustup-init'
        rustup_init.write_text('#!/bin/sh\nmkdir -p "$HOME/.cargo/bin"\n'
                               'cp "$STUB_RUSTUP" "$HOME/.cargo/bin/rustup"\n')
        rustup_init.chmod(0o755)
        self.rustup_sha = hashlib.sha256(rustup_init.read_bytes()).hexdigest()

    def _archive(self, path, mode, member, data):
        with tarfile.open(path, mode) as t:
            info = tarfile.TarInfo(member)
            info.size = len(data)
            info.mode = 0o755
            t.addfile(info, io.BytesIO(data))
        return hashlib.sha256(path.read_bytes()).hexdigest()

    def run_setup(self, **overrides):
        env = {
            **os.environ,
            'PATH': f"{self.bin}:{os.environ['PATH']}",
            'YARD_CHECK_PREFIX': str(self.root),
            'YARD_CHECK_SKIP_ROOT_CHECK': '1',
            'STUB_STATE': str(self.state),
            'STUB_FIX': str(self.fix),
            'STUB_LANE_HOME': str(self.root / 'home' / 'lane'),
            'STUB_RUSTUP': str(self.rustup_stub),
            'YARD_CHECK_SHELLCHECK_URL': 'https://example.invalid/shellcheck.tar.xz',
            'YARD_CHECK_SHELLCHECK_SHA256': self.sc_sha,
            'YARD_CHECK_NEXTEST_URL': 'https://example.invalid/nexte/linux',
            'YARD_CHECK_NEXTEST_SHA256': self.nx_sha,
            'YARD_CHECK_RUSTUP_URL': 'https://example.invalid/rustup-init',
            'YARD_CHECK_RUSTUP_SHA256': self.rustup_sha,
            **overrides,
        }
        return subprocess.run(['bash', str(SETUP), str(self.src), self.fiber],
                              env=env, capture_output=True, text=True)

    def clear_calls(self):
        (self.state / 'calls.log').unlink(missing_ok=True)

    def calls(self):
        log = self.state / 'calls.log'
        return log.read_text().splitlines() if log.exists() else []

    @staticmethod
    def step_lines(r):
        return [line for line in r.stdout.splitlines() if ' exit ' in line]

    def test_first_run_does_every_step(self):
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        lines = self.step_lines(r)
        self.assertEqual([line.split(' exit ')[0] for line in lines], self.STEPS)
        for line in lines:
            self.assertTrue(line.endswith('exit 0'), line)
        self.assertTrue((self.root / 'usr' / 'local' / 'bin' / 'shellcheck').exists())
        self.assertTrue((self.root / 'home' / 'lane' / '.cargo' / 'bin' / 'cargo-nextest').exists())
        self.assertTrue((self.root / 'home' / 'lane' / 'checkout' / '.git').exists())
        self.assertTrue((self.root / 'opt' / 'yard-check' / 'fiber').exists())
        self.assertEqual(
            (self.root / 'opt' / 'yard-check' / 'fiber.commit').read_text().strip(), self.fiber)

    def test_second_run_skips_finished_steps(self):
        first = self.run_setup()
        self.assertEqual(first.returncode, 0, first.stderr)
        self.clear_calls()
        second = self.run_setup()
        self.assertEqual(second.returncode, 0, second.stderr)
        lines = self.step_lines(second)
        self.assertEqual([line.split(' exit ')[0] for line in lines], self.STEPS)
        for line in lines:
            self.assertIn('already done', line)
        calls = '\n'.join(self.calls())
        for text in self.FORBIDDEN_ON_SECOND_RUN:
            self.assertNotIn(text, calls)

    def test_stops_at_failed_step(self):
        r = self.run_setup(FAIL_TOOL='cargo')
        self.assertNotEqual(r.returncode, 0)
        lines = self.step_lines(r)
        self.assertEqual(lines[-1].split(' exit ')[0], 'fetch')
        self.assertNotEqual(lines[-1].split(' exit ')[1], '0')
        self.assertNotIn('fiber', [line.split(' exit ')[0] for line in lines])
        self.assertIn('stopped at fetch', r.stderr)
        self.assertFalse((self.root / 'opt' / 'yard-check' / 'fiber').exists())

    def test_refuses_archive_with_wrong_checksum(self):
        r = self.run_setup(YARD_CHECK_SHELLCHECK_SHA256='0' * 64)
        self.assertNotEqual(r.returncode, 0)
        lines = self.step_lines(r)
        self.assertEqual([line.split(' exit ')[0] for line in lines], ['apt', 'shellcheck'])
        self.assertEqual(lines[-1], 'shellcheck exit 1')
        self.assertFalse((self.root / 'usr' / 'local' / 'bin' / 'shellcheck').exists())

    def test_refuses_rustup_installer_with_wrong_checksum(self):
        r = self.run_setup(YARD_CHECK_RUSTUP_SHA256='0' * 64)
        self.assertNotEqual(r.returncode, 0)
        lines = self.step_lines(r)
        self.assertEqual(lines[-1], 'rustup exit 1')
        self.assertNotIn('nextest', [line.split(' exit ')[0] for line in lines])
        self.assertFalse((self.root / 'home' / 'lane' / '.cargo' / 'bin' / 'rustup').exists())

    def test_version_marker_is_the_last_output_line(self):
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.splitlines()[-1], '# yard-check-machine 1')

    def test_no_version_marker_when_a_step_fails(self):
        r = self.run_setup(FAIL_TOOL='cargo')
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn('# yard-check-machine', r.stdout)

    def test_fiber_build_dirs_and_worktree_removed(self):
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        lane = self.root / 'home' / 'lane'
        self.assertFalse((lane / 'fiber-target').exists())
        self.assertFalse((lane / 'fiber-build').exists())
        listed = git(lane / 'checkout', 'worktree', 'list', '--porcelain')
        self.assertEqual([l for l in listed.splitlines() if l.startswith('worktree ')],
                         [f'worktree {lane / "checkout"}'])

    def test_failed_fiber_cleanup_is_retried_not_skipped(self):
        r = self.run_setup(FAIL_ARG='worktree remove')
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.step_lines(r)[-1].split(' exit ')[0], 'fiber')
        self.assertFalse((self.root / 'opt' / 'yard-check' / 'fiber.commit').exists())
        self.clear_calls()
        second = self.run_setup()
        self.assertEqual(second.returncode, 0, second.stderr)
        fiber_line = [l for l in self.step_lines(second) if l.startswith('fiber ')][0]
        self.assertEqual(fiber_line, 'fiber exit 0')
        self.assertTrue(any('cargo build' in c for c in self.calls()))


class RunTests(unittest.TestCase):
    """The last line is what yard counts as a pass, so only root's own answer
    after a check that ended well may read as one."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='check-run-'))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.opt = self.tmp / 'opt' / 'yard-check'
        self.opt.mkdir(parents=True)
        self.lane = self.tmp / 'home' / 'lane'
        (self.lane / 'checkout').mkdir(parents=True)
        self.bin = self.tmp / 'bin'
        self.bin.mkdir()
        self.script(self.bin / 'runuser', 'while [ "$1" != -- ]; do shift; done\nshift\nexec "$@"')
        self.script(self.bin / 'pkill', 'exit 0')
        self.script(self.opt / 'setup.sh', f'echo "$@" >>"{self.tmp}/setups"')
        self.script(self.opt / 'prepare-check.sh', f'echo "$@" >"{self.tmp}/prepared"')

    @staticmethod
    def script(path, body):
        path.write_text('#!/bin/sh\n' + body + '\n')
        path.chmod(0o755)

    def run_check(self, check, *env, timeout='60'):
        return subprocess.run(
            ['bash', str(RUN), 'https://example.invalid/r.git', WIP_REF, 'abc', 'base', '32',
             timeout, check, *env],
            env={**os.environ, 'PATH': f"{self.bin}:{os.environ['PATH']}",
                 'YARD_CHECK_PREFIX': str(self.tmp), 'YARDD_OWN': 'not for a check'},
            capture_output=True, text=True)

    def test_pass_names_the_commit_and_sees_only_the_given_environment(self):
        for _ in range(2):
            r = self.run_check('pwd; env', 'ONLY=here now')
            self.assertEqual(r.returncode, 0, r.stderr)
            lines = r.stdout.splitlines()
            self.assertEqual(lines[-1], '# yard-check passed abc')
            self.assertIn(str(self.lane / 'checkout'), lines)
            self.assertIn('ONLY=here now', lines)
            self.assertNotIn('YARDD_OWN', r.stdout)
        # Set up once, prepared each time.
        self.assertEqual((self.tmp / 'setups').read_text(),
                         'https://example.invalid/r.git base\n')
        self.assertEqual((self.tmp / 'prepared').read_text(),
                         f'https://example.invalid/r.git {WIP_REF} abc base 32\n')

    def test_a_failed_check_cannot_print_itself_a_pass(self):
        r = self.run_check('echo "# yard-check passed abc"; exit 3')
        self.assertEqual(r.returncode, 1)
        self.assertEqual(r.stdout.splitlines()[-1], '# yard-check failed 3')

    def test_what_says_nothing_of_the_commit_gives_no_answer(self):
        runs = [self.run_check('exit 75'), self.run_check('sleep 30', timeout='1')]
        self.script(self.opt / 'prepare-check.sh', 'exit 75')
        runs.append(self.run_check('true'))
        self.script(self.opt / 'setup.sh', 'exit 1')
        runs.append(self.run_check('true'))
        for r in runs:
            self.assertEqual(r.returncode, 75)
            self.assertNotIn('# yard-check', r.stdout)
        # A setup that failed is run again.
        self.script(self.opt / 'prepare-check.sh', 'exit 0')
        self.assertEqual(self.run_check('true').returncode, 75)


# Program that stands in for root and lane tools; behaviour is by program name.
FAKE_CMD = r'''#!/usr/bin/env python3
import os, shutil, sys
name = os.path.basename(sys.argv[0])
args = sys.argv[1:]
state = os.environ['STUB_STATE']

def mark(key):
    return os.path.join(state, key)

def log(text):
    with open(os.path.join(state, 'calls.log'), 'a') as f:
        f.write(text + '\n')

if name == 'runuser':
    rest = args[args.index('--') + 1:]
    log(' '.join(rest))
    fail_arg = os.environ.get('FAIL_ARG')
    if fail_arg and fail_arg in ' '.join(rest):
        sys.exit(1)
    os.execvp(rest[0], rest)
log(' '.join([name] + args))
if os.environ.get('FAIL_TOOL') == name:
    sys.exit(1)
if name == 'dpkg':
    sys.exit(0 if os.path.exists(mark('apt')) else 1)
if name == 'apt-get':
    if 'install' in args:
        open(mark('apt'), 'w').close()
    sys.exit(0)
if name == 'id':
    sys.exit(0 if os.path.exists(mark('lane')) else 1)
if name == 'useradd':
    os.makedirs(os.environ['STUB_LANE_HOME'], exist_ok=True)
    open(mark('lane'), 'w').close()
    sys.exit(0)
if name == 'curl':
    out = args[args.index('-o') + 1]
    url = args[-1]
    if 'shellcheck' in url:
        src = 'shellcheck.tar.xz'
    elif 'nexte' in url:
        src = 'nextest.tar.gz'
    elif 'rustup' in url:
        src = 'rustup-init'
    else:
        sys.exit(22)
    shutil.copy(os.path.join(os.environ['STUB_FIX'], src), out)
    sys.exit(0)
if name == 'rustup':
    if args[:2] == ['toolchain', 'list']:
        if os.path.exists(mark('toolchains')):
            sys.stdout.write(open(mark('toolchains')).read())
    elif args[:2] == ['toolchain', 'install']:
        with open(mark('toolchains'), 'a') as f:
            f.write(args[2] + '-x86_64-unknown-linux-gnu\n')
    sys.exit(0)
if name == 'cargo':
    if args[:1] == ['build']:
        target = os.path.join(os.environ['CARGO_TARGET_DIR'], 'debug')
        os.makedirs(target, exist_ok=True)
        path = os.path.join(target, 'fiber')
        with open(path, 'w') as f:
            f.write('#!/bin/sh\necho fiber\n')
        os.chmod(path, 0o755)
    sys.exit(0)
sys.exit(0)
'''


if __name__ == '__main__':
    unittest.main()
