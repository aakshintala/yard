#!/bin/sh
# Cross-clippy never links these target objects. Host build scripts keep their
# real compiler; this is set only for aarch64-apple-darwin.
out=
previous=
for arg do
  if [ "$previous" = -o ]; then out=$arg; fi
  previous=$arg
done
# ar receives flags and then the archive name, rather than -o.
if [ -z "$out" ]; then
  case "${1:-}" in
    *r*) out=${2:-} ;;
  esac
fi
if [ -n "$out" ]; then
  mkdir -p "$(dirname "$out")" && : > "$out"
fi
