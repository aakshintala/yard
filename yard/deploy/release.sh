#!/bin/sh
# The token is supplied to gh through its environment, never an argument.
exec python3 "$(dirname "$0")/release.py" "$@"
