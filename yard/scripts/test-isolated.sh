#!/usr/bin/env bash
# Runs the command it is given (the yard `cargo test` run) with the
# environment a lane hands its tests pointed at a recorder, and fails if
# anything connected (t-905). This comment owns the rule.
#
#   test-isolated.sh cargo test --lib
#
# A test reaches `yardd` only at an address it made itself. The recorder
# stands where a lane's `yardd` does: `YARD_URL` names a loopback port it
# listens on, `YARD_CONFIG` a copy of yard.example.toml, whose socket is
# a unix socket it listens on, and `HOME` is an empty temp dir. A connection to either is a
# test that took an inherited address: the script prints the process that
# connected (its test binary, by its pid) and exits 1. The command's own
# exit status is the script's when nothing connected.
set -uo pipefail
[ "$#" -gt 0 ] || { echo "test-isolated.sh: no command given" >&2; exit 2; }

dir="$(mktemp -d /tmp/yard-iso.XXXXXX)" || exit 1
log="$dir/connections"
: > "$log"
mkdir "$dir/home"
cp "$(dirname "$0")/../yard.example.toml" "$dir/yard.toml"

python3 -I - "$dir" "$log" <<'PY' &
import os, socket, subprocess, struct, sys, threading
d, log = sys.argv[1], sys.argv[2]
u = socket.socket(socket.AF_UNIX); u.bind(d + "/yardd.sock"); u.listen(64)
t = socket.socket(); t.bind(("127.0.0.1", 0)); t.listen(64)
open(d + "/port", "w").write(str(t.getsockname()[1]))
def peer(c, kind):
    pid = ""
    try:
        if kind == "unix":
            if hasattr(socket, "SO_PEERCRED"):
                pid = struct.unpack("3i", c.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[1]
            else:
                pid = c.getsockopt(0, 2, 4) and struct.unpack("i", c.getsockopt(0, 2, 4))[0]
        else:
            out = subprocess.run(["lsof", "-nP", "-t", "-iTCP@127.0.0.1:%d" % c.getpeername()[1]],
                                 capture_output=True, text=True).stdout.split()
            pid = next((p for p in out if p != str(os.getpid())), "")
    except Exception:
        pass
    name = ""
    if pid:
        name = subprocess.run(["ps", "-o", "comm=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    with open(log, "a") as f:
        f.write("%s connection from pid %s (%s)\n" % (kind, pid or "?", name or "unknown binary"))
    c.close()
def serve(s, kind):
    while True:
        c, _ = s.accept()
        threading.Thread(target=peer, args=(c, kind), daemon=True).start()
threading.Thread(target=serve, args=(u, "unix"), daemon=True).start()
serve(t, "tcp")
PY
recorder=$!
for _ in $(seq 1 100); do [ -s "$dir/port" ] && break; sleep 0.1; done
[ -s "$dir/port" ] || { echo "test-isolated.sh: the recorder did not start" >&2; kill "$recorder" 2>/dev/null; exit 1; }

YARD_URL="http://127.0.0.1:$(cat "$dir/port")" \
  YARD_CONFIG="$dir/yard.toml" \
  YARD_TOKEN="isolated" \
  HOME="$dir/home" \
  "$@"
status=$?
sleep 0.3
kill "$recorder" 2>/dev/null
wait "$recorder" 2>/dev/null
if [ -s "$log" ]; then
  echo "test-isolated.sh: a test reached an address it inherited, not its own:" >&2
  cat "$log" >&2
  rm -rf "$dir"
  exit 1
fi
rm -rf "$dir"
exit "$status"
