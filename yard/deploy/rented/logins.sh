#!/bin/sh
# Setup step `logins` of a rented lane host (docs/design/machines.md,
# "First-time setup"): is `yard-lane` signed in to each model tool? yardd sends
# this text to the machine and runs it as root:
#
#   sh logins.sh <a tool's own question, as one argument: "claude auth status">...
#
# `--person-says` asks for the file the person makes once they have signed in to
# the tools that have no such question.
#
# It only asks: signing in is the person's, and yard never copies a login.
set -eu

R=${YARD_SETUP_TEST_ROOT:-}
lane=/var/lib/yard-lane
path=$lane/.local/bin:$lane/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin
if [ -z "$R" ]; then
  PATH=/usr/bin:/bin:/usr/sbin:/sbin
  export PATH
else
  path=$PATH
fi
cd /
missing=
for question; do
  if [ "$question" = --person-says ]; then
    [ -e "$R$lane/.yard-signed-in" ] || missing="$missing the-tools-yard-cannot-check"
    continue
  fi
  # The words are yard's own, with no quoting in them.
  # shellcheck disable=SC2086
  runuser -u yard-lane -- env HOME="$R$lane" PATH="$path" timeout 20 $question \
    >/dev/null 2>&1 </dev/null || missing="$missing ${question%% *}"
done
[ -z "$missing" ] || {
  echo "logins: yard-lane is not signed in to:$missing" >&2
  exit 1
}
