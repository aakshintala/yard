#!/usr/bin/env python3
"""Separate, opt-in Antigravity chief trial; never changes the live chief."""
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys

NAME = 'yard-agy-chief-trial'
FIRST = ('This is a read-only trial, not the real chief. Read only; do not post, '
         'write, deploy, use SSH or sudo, or change any settings. Say you are ready.')
BOOT = ('This is the read-only trial, not the real chief. After this restart, '
        'read only; do not post, write, deploy, use SSH or sudo, or change settings. '
        'Say that the trial has reopened.')


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def state_dir():
    state = Path(os.environ.get('XDG_STATE_HOME', Path.home() / '.local/state')) / NAME
    state.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(state, 0o700)
    return state


def session():
    state = state_dir()
    with (state / 'lock').open('w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        (state / 'error').unlink(missing_ok=True)
        run('agy', 'login', '--status', stdout=subprocess.DEVNULL)
        path = state / 'conversation'
        if path.exists():
            ident = path.read_text().strip()
            if not ident or '\n' in ident:
                raise ValueError('The trial conversation ID is empty or invalid; refusing to start a new chat.')
            run('agy', '--conversation', ident, '-i', BOOT)
        else:
            result = run('agy', '-p', FIRST, '--output-format', 'json', capture_output=True, text=True)
            reply = json.loads(result.stdout)
            ident = reply.get('conversation_id')
            if reply.get('status') != 'SUCCESS' or not isinstance(ident, str) or not ident.strip() or '\n' in ident:
                raise ValueError('First turn did not return a successful conversation ID; nothing was saved.')
            temp = state / 'conversation.new'
            fd = os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            with os.fdopen(fd, 'w') as out:
                out.write(ident + '\n')
            os.replace(temp, path)
            run('agy', '--conversation', ident)


def main():
    if sys.argv[1:] == ['session']:
        session()
    elif sys.argv[1:] == ['boot']:
        # An existing tmux session is never replaced or sent another prompt.
        if subprocess.run(['tmux', '-L', NAME, 'has-session', '-t', '=' + NAME],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
            return
        run('tmux', '-L', NAME, 'new-session', '-d', '-s', NAME,
            sys.executable, str(Path(__file__).resolve()), 'session')
    elif sys.argv[1:] == ['attach']:
        os.execvp('tmux', ['tmux', '-L', NAME, 'attach-session', '-t', '=' + NAME])
    else:
        raise ValueError('usage: antigravity-chief {boot|attach|session}')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        message = f'Antigravity trial stopped: {error}'
        print(message, file=sys.stderr)
        if sys.argv[1:] == ['session']:
            try:
                fd = os.open(state_dir() / 'error', os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
                with os.fdopen(fd, 'w') as out:
                    out.write(message + '\n')
            except OSError:
                pass
        sys.exit(1)
