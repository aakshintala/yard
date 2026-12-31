#!/bin/sh
# Write standard input to a file that only its reader, root, can open
# (docs/design/machines.md, "Secrets on their way in"):
#
#   sh put-secret.sh <file>
#
# The secret is never an argument, and nothing is printed.
set -eu
umask 077
rm -f "$1.new"
mkdir -p "${1%/*}"
cat >"$1.new"
mv -f "$1.new" "$1"
