#!/usr/bin/env bash
# Run one prompt through Muse's CLI headless (`muse exec --json`) and save
# stdout/stderr as a recorded stream for the contract tests.
#
#   scripts/record-muse.sh MODEL NAME [CWD] [SESSION] [EXTRA...] < prompt
#
# MODEL is the CLI's own id, without yard's `muse/` prefix. SESSION
# continues that session; a fresh id is chosen when it is omitted or "".
# EXTRA arguments go to `muse exec` before the prompt file. CANCEL_AFTER=N
# sends the CLI SIGTERM after N seconds. RAW=1 sends the prompt without the
# status instruction. Writes tests/streams/muse-NAME.{stdout,stderr,argv};
# prints the session id and the exit code. Redaction and the leak scan are
# record.sh's.
set -uo pipefail

[ $# -ge 2 ] || { sed -n 2,13p "$0"; exit 2; }
model=$1 name=muse-$2 cwd=${3:-$PWD} session=${4:-}
shift $(( $# < 4 ? $# : 4 ))
here="$(cd "$(dirname "$0")" && pwd)"
out="$here/../tests/streams"
mkdir -p "$out"

prompt="$(cat)"
if [ -z "${RAW:-}" ]; then
  prompt+=$'\n\n'
  prompt+="$(cat "$here/../src/status_instruction.txt")"
fi
[ -n "$session" ] || session=$(uuidgen | tr A-Z a-z)
file=$(mktemp)
trap 'rm -f "$file"' EXIT
printf '%s' "$prompt" > "$file"

argv=(muse exec --json --disable-approval --trust-workspace --disable-sandbox
  --disable-reminders --model "$model" --session-id "$session"
  --workspace "$cwd" "$@" --prompt-file PROMPT --)
printf '%q ' "${argv[@]}" > "$out/$name.argv"; echo >> "$out/$name.argv"
argv[${#argv[@]}-2]=$file
cd "$cwd" || exit 2
"${argv[@]}" < /dev/null > "$out/$name.stdout" 2> "$out/$name.stderr" &
pid=$!
[ -n "${CANCEL_AFTER:-}" ] && sleep "$CANCEL_AFTER" && kill -TERM "$pid" 2>/dev/null
wait "$pid"
code=$?
for f in "$out/$name".{stdout,stderr,argv}; do
  sed -e "s|${HOME:?}|~|g" -e "s/${USER:?}/user/g" "$f" > "$f.tmp" && mv "$f.tmp" "$f"
done
leaks="$("$here/leak-scan.sh" "$out/$name.stdout" "$out/$name.stderr" "$out/$name.argv" 2>&1)" || {
  [ -n "$leaks" ] && printf '%s\n' "$leaks" >&2
  rm -f "$out/$name".{stdout,stderr,argv}
  echo "record-muse.sh: leak-scan hit, stream deleted" >&2
  exit 3
}
echo "session=$session exit=$code stream=$out/$name.stdout"
exit $code
