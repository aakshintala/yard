#!/usr/bin/env bash
# Run one prompt through Claude Code headless and save stdout/stderr as a
# recorded stream for the contract tests.
#
#   scripts/record.sh MODEL NAME [CWD] [SESSION] < prompt
#
# Copied from aakshintala/delegate scripts/record.sh at commit
# d49f502d038d0eb01c0abac6388e2f7387591f8e, cut to the one harness yard
# drives and to this crate's tests/streams.
#
# SESSION resumes that session; a fresh id is chosen when it is omitted.
# CANCEL_AFTER=N sends the CLI SIGTERM after N seconds. RAW=1 sends the
# prompt without the status instruction, as for a slash command.
# Writes tests/streams/NAME.{stdout,stderr,argv}; prints the session id and
# the exit code.
set -uo pipefail

[ $# -ge 2 ] || { sed -n 2,14p "$0"; exit 2; }
model=$1 name=$2 cwd=${3:-$PWD} session=${4:-}
here="$(cd "$(dirname "$0")" && pwd)"
out="$here/../tests/streams"
mkdir -p "$out"

prompt="$(cat)"
if [ -z "${RAW:-}" ]; then
  prompt+=$'\n\n'
  prompt+="$(cat "$here/../src/status_instruction.txt")"
fi

argv=(claude -p --output-format stream-json --verbose --model "$model" --permission-mode auto)
if [ -n "$session" ]; then argv+=(--resume "$session")
else session=$(uuidgen | tr A-Z a-z); argv+=(--session-id "$session"); fi

printf '%q ' "${argv[@]}" > "$out/$name.argv"; echo >> "$out/$name.argv"
cd "$cwd" || exit 2
"${argv[@]}" -- "$prompt" < /dev/null > "$out/$name.stdout" 2> "$out/$name.stderr" &
pid=$!
[ -n "${CANCEL_AFTER:-}" ] && sleep "$CANCEL_AFTER" && kill -TERM "$pid" 2>/dev/null
wait "$pid"
code=$?
# Redact the user's setup (see redact.jq) and home-directory name; non-JSON
# lines pass through.
for f in "$out/$name".{stdout,stderr,argv}; do
  jq -rR -L "$here" 'include "redact"; (fromjson? | redact | tojson) // .' "$f" | sed "s/${USER:?}/user/g" > "$f.tmp" && mv "$f.tmp" "$f"
done
# Leak-scan the files just written. On a hit the stream is deleted and
# recording fails: a stream quoting a pattern is not committed.
leaks="$("$here/leak-scan.sh" "$out/$name.stdout" "$out/$name.stderr" "$out/$name.argv" 2>&1)" || {
  [ -n "$leaks" ] && printf '%s\n' "$leaks" >&2
  rm -f "$out/$name".{stdout,stderr,argv}
  echo "record.sh: leak-scan hit, stream deleted" >&2
  exit 3
}
echo "session=$session exit=$code stream=$out/$name.stdout"
exit $code
