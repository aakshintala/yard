#!/usr/bin/env bash
# Checks the heap figures of yard/docs/design/app-footprint.md against the
# readings kept in yard/docs/design/app-footprint-heap-b949.txt (t-753):
# the size buckets add up to the `heap -s` totals, the nodes of 128 KB or more
# have the owners the doc names, and the stack gap is the one the doc states.
# A change to either file that breaks one of them fails here.
set -euo pipefail
cd "$(dirname "$0")/../.."
doc=yard/docs/design/app-footprint.md
data=yard/docs/design/app-footprint-heap-b949.txt
fail=0
need() { grep -qF -- "$2" "$doc" || { echo "doc lacks $1: $2" >&2; fail=1; }; }

# `heap -s`: exact sizes, so the buckets must add up to the totals.
read -r nodes bytes b1 b2 b3 b4 n1 n2 n3 n4 < <(awk '
  /^## /{s=$0; next}
  s=="## heap -s" && /Sizes:/ {
    sub(/.*Sizes: /,""); for(i=1;i<=NF;i++){
      split($i,a,"["); sz=a[1]; n=a[2]+0
      if (sz ~ /KB$/){sub(/KB$/,"",sz); sz*=1024} else sz+=0
      if(sz<1024)k=1; else if(sz<4096)k=2; else if(sz<131072)k=3; else k=4
      c[k]+=n; b[k]+=n*sz; tn+=n; tb+=n*sz } }
  END{print tn, tb, b[1], b[2], b[3], b[4], c[1], c[2], c[3], c[4]}' "$data")
header=$(awk '/^## heap -s/{f=1} f&&/nodes \(/{print $3, $5; exit}' "$data" | tr -d '(')
[ "$nodes $bytes" = "$header" ] || { echo "buckets sum to $nodes nodes $bytes bytes, heap -s says $header" >&2; fail=1; }
fmt() { printf "%s" "$1" | sed -e :a -e 's/\(.*[0-9]\)\([0-9]\{3\}\)/\1,\2/;ta'; }
need "node total" "$(fmt "$nodes") nodes"
need "byte total" "$(fmt "$bytes") bytes"
need "under 1 KB nodes" "$(fmt "$n1") nodes under 1 KB"
need "1 to 4 KB nodes" "$n2 of 1 to under 4 KB"
need "4 to 128 KB nodes" "$n3 of 4 to under 128 KB"
need "128 KB or more nodes" "$n4 of 128 KB or more"

# Nodes of 128 KB or more, by allocating function.
read -r big ureq rune aws < <(awk -F'\t' '
  /^## /{s=$0; next}
  s ~ /^## heap --addresses/ && $1>=131072 { big++; if($2~/4ureq/)u++; else if($2~/4rune/)r++; else if($2~/aws_lc/)a++ }
  END{print big+0, u+0, r+0, a+0}' "$data")
[ "$big $ureq $rune $aws" = "$n4 4 2 1" ] || { echo "nodes of 128 KB or more: $big (ureq $ureq, rune $rune, aws-lc $aws), want $n4 (4, 2, 1)" >&2; fail=1; }
need "ureq owners" "four of 128 KB are \`ureq\`"
need "rune owners" "two of 128 KB are Rune's paint build"
need "aws-lc owner" "one of 144 KB is the \`aws-lc\`"

# The stack gap.
ns=$(awk '/Malloc blocks with no stack:/{print $6, $9; exit}' "$data")
[ "$ns" = "1015 40K" ] || { echo "no-stack line reads '$ns'" >&2; fail=1; }
need "stack gap" "1,015 blocks, 40 KB"

[ "$fail" = 0 ] && echo "footprint-heap-check: ok ($nodes nodes, $bytes bytes; $big nodes of 128 KB or more)"
exit "$fail"
