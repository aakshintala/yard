#!/bin/sh
# The checks of the repo's files as a whole, not of what the code does (t-582).
# Under the light-gate trial a PR's CI runs formatting and clippy only and the
# full suite runs on main, so a check of this kind could fail only once two
# PRs combine. These run in seconds: in the PR's fmt/clippy job, as the yard
# repo's `merge_check`, and in the local check.
#
# Usage, from the repo root (the dir holding yard/):
#   sh yard/scripts/repo-checks.sh [<check>...]
# Each check named runs, default all, in this order:
#   merge-check  no two migrations at one version (`migration_clashes`, below),
#                warn when more than 50 migrations follow the baseline,
#                then scripts/merge-check.sh's clippy on the merged tree when
#                main has moved (its header has the rule; CARGO names its cargo)
#   leak-scan    `leak_scan`, below, on harness/tests/streams
#   deploy       the systemd units, the Mac's launchd plists and
#                deploy/INSTALL.md say what yardd and the workers need
#   release      the release jobs and their push-to-main conditions remain in CI
#   briefs       the briefs carry the phrases their jobs depend on
#   fixtures     each GitHub fixture is replayed by a test in replay.rs
#   hermetic     scripts/hermetic.sh, the hermetic-test lint, literal-main,
#                and the ticket-history boundary source scan: no build
#   features     no dev-dependency changes the features of a package the
#                normal build uses (t-851): `cargo tree` (CARGO names its
#                cargo, default `cargo`), no build. `cargo test` resolves
#                features with dev-dependencies and `cargo build` without, so
#                a difference makes the yard binary a test builds
#                (testing::yard_binary) recompile that package and every
#                crate above it. The fix: turn the feature on in
#                [dependencies] too.
# It prints each failure as `<file>:<line>: <what>`, then each check's result
# and time, and exits 1 naming each check that failed as `scan:<check>` on its
# last line, which yardd reads as the failure's name (2 on a usage error).
#
# `leak_scan` and `migration_clashes` are functions here, which
# harness/scripts/leak-scan.sh and scripts/merge-check.sh source (with
# REPO_CHECKS_LIB set, which stops this file after the functions) to run alone.
#
# The files are listed once (git's tracked and untracked-not-ignored files,
# less those deleted; outside a clone, every file but target/ and .git/), and
# each check runs its tools once over all the files it reads.
#
# The deploy and briefs checks are rules in the tables below, one per line,
# read by one awk run (`rules_awk`): a line `= <file>` names the file the rows
# under it check, and a row is `<scope>;;<kind>;;<text>[;;<text>]`. A scope:
#   *          the whole file
#   [Name]     a systemd section: its lines, trimmed, blank and `#` lines left
#              out, to the next line that starts with `[`
#   ## Head    a Markdown section: from the first line that starts with the
#              heading to the next line that starts with `## `
#   from:Text  from the first line that starts with Text to the end
#   upto:Text  to the line before the first that starts with Text
#   para:Line  the lines after Line and one blank line, to the next blank one
# A kind, over the scope:
#   has T / lacks T      the text holds T, or does not
#   order A;;B           both are there, A first
#   line T / noline T    a line is exactly T, or none is
#   prefix T / noprefix T  a line starts with T, or none does
#   inlist K;;V          the first line that starts with K, less K, split on
#                        `=`, `:` and spaces, holds V
#   exactly A|B|C        the lines are exactly these
#   sole K=V             every line of the file that starts with `K=`, as
#                        written, is `K=V`, and there is one
#   words< N             fewer than N words (see `words` in rules_awk)
#   lines N              the scope is N lines
#   starts N;;T / contains N;;T   its line N starts with T, or holds it
#   carries F;;P         it holds file F's first line that starts with P, less
#                        that line's first two chars (`> ` of a quote); F
#                        must be a file the table names too
# A line that is `#` or starts with `# ` is a comment (a scope `## Head`
# starts with `##`). No text may hold `;;`.
set -u
# Bytes, not a locale's chars, for sort, comm, grep and awk alike.
LC_ALL=C
export LC_ALL

# The leak scan: recorded streams must hold no recording user's identity or
# setup text. `leak_scan <files>` takes a file naming the files to read, one
# path per line, and prints `<file>: <pattern name>` for each hit, never the
# matched text, so the output cannot leak. One grep over all the files with
# all the patterns at once, one awk to name them. Returns 1 on a hit, 2 when
# grep could not read a file (an unread file is not a clean file), else 0.
# Patterns: the home directory of $USER (a bare $USER is too common a word,
# e.g. "runner" in CI), plus fixed markers for hook output and global
# instruction text. The owner's git name and email are public in every commit,
# so they are not patterns. There is no allowlist: a fixture that quotes a
# pattern stays uncommitted.
leak_scan() {
  leak_files=$1
  [ -s "$leak_files" ] || return 0
  leak_tmp=$(mktemp -d)
  : >"$leak_tmp/table"
  if [ -n "${USER:-}" ]; then
    printf 'home-dir\t/Users/%s\nhome-dir\t/home/%s\n' "$USER" "$USER" >>"$leak_tmp/table"
  fi
  for marker in PONYTAIL QuotaBar 'Global instructions' 'commit freely' mcp__claude_ai Gmail; do
    printf 'marker:%s\t%s\n' "$marker" "$marker" >>"$leak_tmp/table"
  done
  cut -f2 "$leak_tmp/table" >"$leak_tmp/patterns"
  leak_status=0
  # shellcheck disable=SC2046 # one path per word: no repo path holds a space
  grep -HoF -f "$leak_tmp/patterns" -- $(cat "$leak_files") >"$leak_tmp/hits" 2>"$leak_tmp/err" ||
    leak_status=$?
  case $leak_status in
    0)
      awk -F'\t' '
        FILENAME == ARGV[1] { name[$2] = $1; next }
        {
          i = index($0, ":")
          file = substr($0, 1, i - 1)
          key = file SUBSEP name[substr($0, i + 1)]
          if (!(key in seen)) { seen[key] = 1; print file ": " name[substr($0, i + 1)] }
        }
      ' "$leak_tmp/table" "$leak_tmp/hits"
      leak_status=1
      ;;
    1) leak_status=0 ;;
    *)
      echo "leak-scan: grep failed: $(head -n 1 "$leak_tmp/err")" >&2
      leak_status=2
      ;;
  esac
  rm -rf "$leak_tmp"
  return "$leak_status"
}

# Two migrations at one version fail, unless a group in SHARED_VERSIONS (in
# the checks file) lists exactly their slugs: two branches that each add one
# pass their own CI, and only the merged tree shows the clash (t-398).
# `migration_clashes <dir> <checks file> <names>`: <dir> is where the
# migrations are, as shown in the failure; <names> a file naming the
# migration files, one per line, from the caller's list. The block of the
# checks file is read in order, its quoted strings and its `&[` and `]`,
# past its first line (the type and the outer `&[`): the version, then the
# slugs between `&[` and `]`, then the reason, skipped. One sed, one grep, one
# awk. Prints each clash and its files; returns 1 on one.
migration_clashes() {
  clash_dir=$1
  clash_names=$3
  {
    sed -n '/^const SHARED_VERSIONS/,/^];/p' "$2" | sed 1d | grep -o '"[^"]*"\|&\[\|\]' | sed 's/^/L /'
    sed 's/^/N /' "$clash_names"
  } | awk -v dir="$clash_dir" '
    function key(v, slugs,    n, a, i, j, t, k) {
      n = split(slugs, a, " ")
      for (i = 1; i <= n; i++) for (j = i + 1; j <= n; j++) if (a[j] < a[i]) { t = a[i]; a[i] = a[j]; a[j] = t }
      k = v
      for (i = 1; i <= n; i++) k = k " " a[i]
      return k
    }
    $1 == "L" {
      tok = substr($0, 3)
      if (tok == "&[") { inside = 1; slugs = ""; next }
      if (tok == "]") {
        if (inside && version != "") listed[key(version, slugs)] = 1
        inside = 0; version = ""; next
      }
      text = substr(tok, 2, length(tok) - 2)
      if (inside) { slugs = slugs " " text; next }
      if (text ~ /^[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]$/) version = text
      next
    }
    $1 == "N" {
      f = substr($0, 3)
      v = f; sub(/_.*/, "", v)
      slug = f; sub(/^[^_]*_/, "", slug); sub(/\.sql$/, "", slug)
      files[v] = files[v] "\n  " dir "/" f
      slugs_of[v] = slugs_of[v] " " slug
      count[v]++
    }
    END {
      for (v in count) {
        if (count[v] < 2 || key(v, slugs_of[v]) in listed) continue
        print "migration version " v " is in more than one file:" files[v]
        failed = 1
      }
      exit failed
    }
  '
}

# A script that sources this file for the functions above sets REPO_CHECKS_LIB.
[ -n "${REPO_CHECKS_LIB:-}" ] && return 0

if [ ! -d yard/scripts ]; then
  echo "repo-checks.sh: run it from the repo root, the dir holding yard/" >&2
  exit 2
fi

all="merge-check leak-scan deploy release briefs fixtures hermetic features toolchain"
checks="${*:-$all}"
for name in $checks; do
  case " $all " in
    *" $name "*) ;;
    *)
      echo "repo-checks.sh: no check $name (checks: $all)" >&2
      exit 2
      ;;
  esac
done

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
trap 'exit 1' INT TERM

# Milliseconds since the epoch: GNU date's %N, else perl's clock, else whole
# seconds (BSD date has no %N).
now_ms() {
  t=$(date +%s%N 2>/dev/null)
  case $t in
    '' | *[!0-9]*)
      perl -MTime::HiRes=time -e 'printf "%d\n", time() * 1000' 2>/dev/null ||
        echo $(($(date +%s) * 1000))
      ;;
    *) echo $((t / 1000000)) ;;
  esac
}

# Every file of the tree, one path from the root per line, sorted.
list="$scratch/files"
if [ -e .git ]; then
  git ls-files -co --exclude-standard | sort -u >"$scratch/listed"
  git ls-files -d | sort -u >"$scratch/deleted"
  comm -23 "$scratch/listed" "$scratch/deleted" >"$list"
else
  find . \( -name .git -o -name target -o -name node_modules \) -prune -o -type f -print |
    sed 's|^\./||' | sort >"$list"
fi

# The rows of a rules table for awk, `<file>;;<scope>;;<kind>;;<a>;;<b>`.
rows() {
  awk '
    /^# / || /^#$/ || /^[ \t]*$/ { next }
    /^= / { file = substr($0, 3); next }
    { print file ";;" $0 }
  '
}

# The awk that reads rows on stdin, then the files they name, and prints each
# rule that fails as `<file>:<line>: <what>`.
# shellcheck disable=SC2016 # awk's own $ fields, not the shell's
rules_awk='
function trim(s) {
  sub(/^[ \t\r]+/, "", s)
  sub(/[ \t\r]+$/, "", s)
  return s
}
function starts(s, p) { return substr(s, 1, length(p)) == p }
function fail(f, line, what) {
  printf "%s:%d: %s\n", f, line, what
  failed = 1
}
# Sets lo and hi, the first and last line of scope s in f, and slines,
# whether they are a systemd section; returns 0, after saying why, when the
# scope is not in the file.
function scope(f, s,    i, n, p) {
  n = nl[f]; slines = 0
  if (s == "*") { lo = 1; hi = n; return 1 }
  if (s ~ /^\[.*\]$/) {
    for (i = 1; i <= n && trim(text[f, i]) != s; i++) ;
    if (i > n) { fail(f, 1, "no " s " section"); return 0 }
    lo = i + 1
    for (i = lo; i <= n && !starts(text[f, i], "["); i++) ;
    hi = i - 1; slines = 1
    return 1
  }
  if (s ~ /^#/) {
    for (i = 1; i <= n && !starts(text[f, i], s); i++) ;
    if (i > n) { fail(f, 1, "no section " s); return 0 }
    lo = i
    for (i = lo + 1; i <= n && !starts(text[f, i], "## "); i++) ;
    hi = i - 1
    return 1
  }
  if (starts(s, "from:") || starts(s, "upto:")) {
    p = substr(s, 6)
    for (i = 1; i <= n && !starts(text[f, i], p); i++) ;
    if (i > n) { fail(f, 1, "no line starts with " p); return 0 }
    if (starts(s, "from:")) { lo = i; hi = n } else { lo = 1; hi = i - 1 }
    return 1
  }
  if (starts(s, "para:")) {
    p = substr(s, 6)
    for (i = 1; i <= n && text[f, i] != p; i++) ;
    if (i > n || i + 1 > n || text[f, i + 1] != "") {
      fail(f, 1, "no line " p " followed by a blank line"); return 0
    }
    lo = i + 2
    for (i = lo; i <= n && text[f, i] != ""; i++) ;
    hi = i - 1
    return 1
  }
  fail(f, 1, "rules: unknown scope " s)
  return 0
}
# The lines of the scope into ln[1..count] (those of a section trimmed and
# kept, with their line numbers in at[]), and its text, joined by newlines,
# into body. The rows of one scope follow each other: it is read once.
function gather(f, s,    i, t) {
  if (gathered == f SUBSEP s) return
  gathered = f SUBSEP s
  count = 0; body = ""
  for (i = lo; i <= hi; i++) {
    t = text[f, i]
    if (slines) {
      t = trim(t)
      if (t == "" || starts(t, "#")) continue
    }
    count++; ln[count] = t; at[count] = i
    body = (count == 1 ? t : body "\n" t)
  }
}
# The file line the offset p of body is on.
function line_of(p,    t) {
  if (p <= 0) return lo
  t = substr(body, 1, p - 1)
  return lo + gsub(/\n/, "", t)
}
# The words of body, less the open-file limit lines of t-507, which every brief
# that runs tests shares until the harness raises its own limit, and the
# `{{brief}}` and `{{docs}}` placeholders.
function words(    i, t, w, n, c) {
  t = ""
  for (i = 1; i <= count; i++) {
    if (starts(ln[i], "<!-- t-507") || starts(ln[i], "On macOS, raise")) continue
    t = t " " ln[i]
  }
  gsub(/\{\{brief\}\}|\{\{docs\}\}/, "", t)
  gsub(/\t/, " ", t)
  n = split(t, w, " ")
  c = 0
  for (i = 1; i <= n; i++) if (w[i] != "") c++
  return c
}
function check(f, s, k, a, b,    i, j, p, q, key, got, parts, n) {
  if (!(f in nl)) { fail(f, 1, "empty or not read"); return }
  if (!scope(f, s)) return
  gather(f, s)
  where = (s == "*" ? "" : s ": ")
  # The line a rule that finds nothing names: the header of a section, or
  # the first line of the scope.
  head = (slines ? lo - 1 : lo)
  if (k == "has") {
    if (!index(body, a)) fail(f, head, where "lacks " a)
  } else if (k == "lacks") {
    p = index(body, a)
    if (p) fail(f, line_of(p), where "holds " a)
  } else if (k == "order") {
    p = index(body, a); q = index(body, b)
    if (!p) fail(f, lo, where "lacks " a)
    else if (!q) fail(f, lo, where "lacks " b)
    else if (p > q) fail(f, line_of(q), where b " comes before " a)
  } else if (k == "line" || k == "noline" || k == "prefix" || k == "noprefix") {
    for (i = 1; i <= count; i++) {
      if (k ~ /line$/ ? ln[i] == a : starts(ln[i], a)) break
    }
    if (k == "line" && i > count) fail(f, head, where "no line " a)
    if (k == "prefix" && i > count) fail(f, head, where "no line starts with " a)
    if (k == "noline" && i <= count) fail(f, at[i], where "a line is " a)
    if (k == "noprefix" && i <= count) fail(f, at[i], where "a line starts with " a)
  } else if (k == "inlist") {
    for (i = 1; i <= count && !starts(ln[i], a); i++) ;
    if (i > count) { fail(f, head, where "no line starts with " a); return }
    n = split(substr(ln[i], length(a) + 1), parts, /[=: ]/)
    for (j = 1; j <= n && parts[j] != b; j++) ;
    if (j > n) fail(f, at[i], where a " does not list " b)
  } else if (k == "exactly") {
    got = ""
    for (i = 1; i <= count; i++) got = (i == 1 ? ln[i] : got "|" ln[i])
    if (got != a) fail(f, head, where "is " got ", not " a)
  } else if (k == "sole") {
    key = substr(a, 1, index(a, "="))
    n = 0
    for (i = 1; i <= nl[f]; i++) {
      if (!starts(text[f, i], key)) continue
      n++
      if (text[f, i] != a) fail(f, i, "a line is " text[f, i] ", not " a)
    }
    if (n != 1) fail(f, 1, n " lines start with " key ", not one " a)
  } else if (k == "words<") {
    n = words()
    if (n >= a + 0) fail(f, lo, where n " words, not fewer than " a)
  } else if (k == "lines") {
    if (count != a + 0) fail(f, lo, where count " lines, not " a)
  } else if (k == "starts" || k == "contains") {
    if (a + 0 > count) fail(f, lo, where "no line " a)
    else if (k == "starts" && !starts(ln[a], b)) fail(f, at[a], where "line " a " does not start with " b)
    else if (k == "contains" && !index(ln[a], b)) fail(f, at[a], where "line " a " lacks " b)
  } else if (k == "carries") {
    if (!(a in nl)) { fail(f, head, "rules: " a " is not read"); return }
    for (i = 1; i <= nl[a] && !starts(text[a, i], b); i++) ;
    if (i > nl[a]) { fail(f, head, "no line of " a " starts with " b); return }
    if (!index(body, substr(text[a, i], 3))) fail(f, lo, where "lacks " a " line " i " word for word")
  } else {
    fail(f, 1, "rules: unknown kind " k)
  }
}
BEGIN { FS = ";;" }
FILENAME == rowfile { n++; rf[n] = $1; rs[n] = $2; rk[n] = $3; ra[n] = $4; rb[n] = $5; next }
{ text[FILENAME, FNR] = $0; nl[FILENAME] = FNR }
END {
  for (r = 1; r <= n; r++) check(rf[r], rs[r], rk[r], ra[r], rb[r])
  exit failed
}
'

# Runs the rules table on stdin over the files it names: one awk run. A file
# it names that is not in the tree fails.
run_rules() {
  rows >"$scratch/rows"
  cut -d';' -f1 "$scratch/rows" | sort -u >"$scratch/named"
  rules_status=0
  for missing in $(comm -23 "$scratch/named" "$list"); do
    echo "$missing:1: missing"
    rules_status=1
  done
  # shellcheck disable=SC2046 # one path per word: no repo path holds a space
  awk -v rowfile="$scratch/rows" "$rules_awk" "$scratch/rows" $(comm -12 "$scratch/named" "$list") || rules_status=1
  return "$rules_status"
}

check_merge_check() {
  python3 yard/scripts/released-steps.py check || return 1
  grep '^yard/store/src/store/migrations/[^/]*\.sql$' "$list" | sed 's|.*/||' | sort >"$scratch/migrations"
  if [ ! -s "$scratch/migrations" ]; then
    echo "yard/store/src/store/migrations:1: no migrations"
    return 1
  fi
  migration_count=$(awk '$0 != "0000_baseline.sql" { n++ } END { print n+0 }' "$scratch/migrations")
  if [ "$migration_count" -gt 50 ]; then
    echo "yard/store/src/store/migrations:1: warning: $migration_count migrations follow the baseline; a squash is due (contracts.md, Migrations)"
  fi
  if ! migration_clashes yard/store/src/store/migrations yard/store/src/store/migration_checks.rs "$scratch/migrations"; then
    echo "Rename the newer migration to a version after every migration on the base branch:"
    echo "the UTC time it is written, as YYYYMMDDHHMM (contracts.md, Migrations)."
    return 1
  fi
  echo "merge-check.sh: no two migrations share a version outside SHARED_VERSIONS"
  MERGE_CHECK_VERSIONS_DONE=1 sh yard/scripts/merge-check.sh yard
}

check_leak_scan() {
  # The listed files, read by one grep: no second walk of the directory.
  grep '^yard/harness/tests/streams/' "$list" >"$scratch/streams"
  if [ ! -s "$scratch/streams" ]; then
    echo "yard/harness/tests/streams:1: no recorded streams to scan"
    return 1
  fi
  leak_scan "$scratch/streams"
}

check_deploy() {
  deploy_status=0
  run_rules <<'EOF' || deploy_status=1
= yard/deploy/systemd/yardd.service
# systemd stops the whole unit when the kernel kills one process of it for
# memory, unless the unit says to continue: a killed compiler would take every
# lane's job down with yardd.
[Service];;line;;OOMPolicy=continue
# Stopping yardd leaves the job supervisors it started running.
*;;sole;;KillMode=process
# yardd runs as `yard` and gets both App keys from systemd, never from a file
# `yard` can read (docs/design/identities.md, section 5).
[Service];;line;;User=yard
[Service];;prefix;;LoadCredential=agents.pem:
[Service];;prefix;;LoadCredential=reviewer.pem:
# A missing key file does not stop the unit: yardd starts with no GitHub
# connection, and refuses a configured key that reads not-connected
# (docs/design/setup.md, section 8).
[Service];;line;;SetCredential=agents.pem:not-connected
[Service];;line;;SetCredential=reviewer.pem:not-connected
# The socket's dir keeps today's mode, and the unit names no group that may
# not exist; the drop-in below adds both where `socket_group` is set
# (identities.md ticket 5, D-62-1 5).
[Service];;line;;RuntimeDirectoryMode=0750
[Service];;noprefix;;SupplementaryGroups

= yard/deploy/systemd/yardd.service.d/socket-group.conf
[Service];;line;;RuntimeDirectoryMode=0711
[Service];;line;;SupplementaryGroups=yard-clients

= yard/deploy/systemd/yard-worker.service
# Starting the worker starts the runner, and the worker starts after it
# (worker.md W6). Its bare repositories' git asks `yard credential`, which
# reads YARD_CONFIG.
[Unit];;line;;Requires=yard-runner.service
[Unit];;inlist;;After=;;yard-runner.service
[Service];;line;;User=yard-worker
[Service];;line;;ExecStart=/usr/local/bin/yard worker
[Service];;line;;Environment=YARD_CONFIG=/etc/yard/yard.toml
[Service];;line;;SupplementaryGroups=yard-clients

= yard/deploy/systemd/yard-runner.service
# The runner runs as the lane user in the lanes slice and checks at start
# that it cannot read the worker's token or write its lease. Jobs inherit its
# PATH, and the toolchain installed as the lane user (INSTALL.md section 9) is
# on it. yardd.service owns /run/yard; a second unit there would remove it.
# The runner holds no token: nothing in its unit names one.
[Service];;line;;User=yard-lane
[Service];;line;;Group=yard-worker
[Service];;line;;Slice=yard-lanes.slice
[Service];;line;;RuntimeDirectory=yard-runner
[Service];;line;;ExecStart=/usr/local/bin/yard runner --confined
[Service];;line;;KillMode=process
[Service];;line;;OOMPolicy=continue
[Service];;inlist;;Environment=PATH=;;/var/lib/yard-lane/.cargo/bin
[Service];;noline;;RuntimeDirectory=yard
[Service];;line;;SupplementaryGroups=yard-clients
[Service];;lacks;;TOKEN
[Service];;lacks;;token

= yard/deploy/launchd/dev.yard.runner.plist
# The Mac's runner, as yard-lane in the worker's group, outlives no job
# (t-1254): the launchd form of yard-runner.service, with no secret in a file
# every user reads; the harness credentials come from yard-lane's own file.
*;;has;;<string>yard-lane</string>
*;;has;;<key>GroupName</key>
*;;has;;<key>AbandonProcessGroup</key>
*;;has;;exec /usr/local/bin/yard runner --confined
*;;has;;then /usr/local/sbin/yard-update --gate || exit 1; fi;
*;;has;;/var/lib/yard-lane/.config/yard/harness.env
*;;has;;/var/lib/yard-lane/.cargo/bin
*;;lacks;;TOKEN
*;;lacks;;token

= yard/deploy/launchd/dev.yard.worker.plist
*;;has;;<key>UserName</key>
*;;has;;<string>yard-worker</string>
*;;has;;<string>/etc/yard/worker.toml</string>
*;;has;;<string>worker</string>
*;;has;;then /usr/local/sbin/yard-update --gate || exit 1; fi; exec /usr/local/bin/yard
*;;lacks;;yard-lane</string>

# The update helper on a Mac: launchd orders no jobs, so both daemons ask its
# gate before anything else (docs/design/worker.md, section 9a, D-1358-1).
= yard/deploy/launchd/dev.yard.update.plist
*;;has;;<string>/usr/local/sbin/yard-update</string>
*;;has;;<string>/private/var/lib/yard-update/request</string>
*;;has;;<key>RunAtLoad</key>
*;;lacks;;<key>UserName</key>

= yard/deploy/systemd/yard-update-gate.conf
# The gate is a check at each start. Requires= or Wants= on the boot unit would
# start it from inside a helper that starts yardd, while that holds the lock.
[Unit];;line;;After=yard-update-boot.service
[Unit];;noprefix;;Requires
[Unit];;noprefix;;Wants
[Service];;line;;ExecStartPre=+/usr/local/sbin/yard-update --gate

= yard/deploy/systemd/yard-update-boot.service
[Service];;line;;Type=oneshot
[Service];;line;;ExecStart=/usr/local/sbin/yard-update --boot
[Service];;line;;TimeoutStartSec=infinity
[Install];;line;;WantedBy=multi-user.target

= yard/deploy/systemd/yard-update.path
[Path];;line;;PathExists=/var/lib/yard-update/request/request.json
[Path];;line;;Unit=yard-update.service

= yard/deploy/systemd/yard-update.service
[Unit];;inlist;;After=;;yard-update-boot.service
[Unit];;line;;StartLimitIntervalSec=0
[Service];;line;;ExecStart=/usr/local/sbin/yard-update
[Service];;line;;TimeoutStartSec=infinity

= yard/deploy/systemd/yard-lanes.slice
[Slice];;exactly;;MemoryHigh=70%|MemoryMax=80%|CPUWeight=50

= yard/deploy/systemd/yard-review-worker.service
# The review worker runs as `yard-review`, and its runner as
# `yard-review-run` with no token (identities.md ticket 6).
[Unit];;line;;Requires=yard-review-runner.service
[Service];;line;;User=yard-review
[Service];;line;;Environment=YARD_WORKER_CONFIG=/etc/yard/review-worker.toml
[Service];;line;;ExecStart=/usr/local/bin/yard worker

= yard/deploy/systemd/yard-review-runner.service
[Service];;line;;User=yard-review-run
[Service];;line;;Group=yard-review
[Service];;line;;RuntimeDirectory=yard-review-runner
[Service];;line;;ExecStart=/usr/local/bin/yard runner --confined
[Service];;lacks;;TOKEN
[Service];;lacks;;token

= yard/deploy/INSTALL.md
# The check machine's two scripts and the root-owned Fiber binary they install
# are named where section 14 says what they do.
## 14. Check machine;;has;;setup-check-machine.sh
## 14. Check machine;;has;;prepare-check.sh
## 14. Check machine;;has;;/opt/yard-check/fiber
# An upgrade that only replaced the binaries would leave the installed unit
# without the settings the new one ships.
## Upgrade;;has;;deploy/systemd/yardd.service /etc/systemd/system/
## Upgrade;;has;;systemctl daemon-reload
# An install from before the briefs dir has none; the upgrade stops the
# service, so a failed copy would leave it stopped.
## Upgrade;;order;;install -d -m 755 /usr/local/share/yard/briefs;;briefs/*.md /usr/local/share/yard/briefs/
# With the old relative `briefs` the start fails: the config is edited before
# yardd starts, and `yard doctor` runs as section 8 runs it.
## Upgrade;;order;;briefs = "/usr/local/share/yard/briefs";;systemctl start yardd
## Upgrade;;has;;sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard doctor
# The worker and the runner: the socket the runner unit makes, both units
# enabled, the token file the worker user's alone.
*;;has;;useradd --system
*;;has;;yard-worker
*;;has;;yard-lane
*;;has;;/etc/yard/worker.toml
*;;has;;runner = "/run/yard-runner/runner.sock"
*;;has;;lease = "/var/lib/yard-worker/lease"
*;;has;;install -m 400 -o yard-worker -g yard-worker
*;;has;;systemctl enable --now yard-runner yard-worker
*;;has;;loginctl enable-linger yard-lane
# `useradd -g yard-review` gives the review runner no group of its own, so the
# dirs it owns are installed in `yard-review`.
*;;has;;--shell /usr/sbin/nologin -g yard-review yard-review-run
*;;has;;install -d -o yard-review-run -g yard-review -m 0700
*;;lacks;;-g yard-review-run
# The box's host gets a worker token, so no job runs in yardd; the socket
# group is set; every path's owner and mode is listed and checked (D-62-1 2, 4).
*;;has;;groupadd --system yard-clients
*;;has;;| `[service] socket_group` | `yard-clients` |
*;;has;;| `[hosts.<name>] worker_token` | `/etc/yard/yardd-worker.token`
*;;has;;yard token issue --identity worker:<host>
*;;has;;## 10. Paths, owners and modes
*;;has;;| `/var/lib/yard-worker/worker.token`: the worker's token | `token_file` in `worker.toml` | `yard-worker` | 0400 |
*;;has;;| `/var/lib/yard-worker/bare`: the worker's bare repositories | `bare` in `worker.toml` | `yard-worker` | 0700 |
*;;has;;bare = "/var/lib/yard-worker/bare"
*;;has;;sudo yard check-perms --config /etc/yard/yard.toml --worker-config /etc/yard/worker.toml
*;;has;;for user in yard yard-worker yard-lane; do sudo usermod -aG yard-clients "$user"; done
*;;has;;deploy/systemd/yardd.service.d/socket-group.conf /etc/systemd/system/yardd.service.d/
# The review worker (identities.md ticket 6).
*;;has;;yard review trust-on
*;;has;;yard token issue --identity worker:review
*;;has;;install -m 600 -o yard-review -g yard-review <token-file> /etc/yard/review.token
*;;has;;runner = "/run/yard-review-runner/runner.sock"
# The move off yardd's user: a reader of the plain upgrade is sent there
# before its first command; it stops every lane first, makes the group before
# the units that name it, and ends by revoking every token and issuing fresh
# ones before lanes run (identities.md section 6, step 5).
from:## Upgrade;;order;;Moving an install off `yardd`'s user;;sudo systemctl stop yardd
### Moving an install off `yardd`'s user;;order;;yard lane stop;;sudo systemctl stop yardd
### Moving an install off `yardd`'s user;;order;;sudo systemctl stop yardd;;pgrep -u yard
### Moving an install off `yardd`'s user;;order;;pgrep -u yard;;Make the group and users, with
### Moving an install off `yardd`'s user;;order;;Make the group and users, with;;Install the new binaries, briefs and units
### Moving an install off `yardd`'s user;;order;;Install the new binaries, briefs and units;;Start `yardd`
### Moving an install off `yardd`'s user;;order;;Start `yardd`;;yard token revoke --all
### Moving an install off `yardd`'s user;;order;;yard token revoke --all;;yard token issue --identity role:<name>
### Moving an install off `yardd`'s user;;order;;yard token issue --identity role:<name>;;then let lanes run
EOF
  return "$deploy_status"
}

check_briefs() {
  run_rules <<'EOF'
# A reviewer reports an unsettled behaviour as a `spec_gap` finding with no
# `UNDECIDED:` prefix. Until RR4 the fix and verify briefs treat it as an
# undecided finding, so a fix proposes a doc line and a verify holds a
# user-visible one for surveyor.
# t-3309: a status note and the stand-up summary take the owner's four headings,
# in this order (roles.md, "The template"); the stand-up has no From you.
= yard/briefs/status.md
*;;has;;**What changed**
*;;has;;**What's going right**
*;;has;;**What's going wrong**
*;;has;;**What I'm doing next**
*;;has;;**From you:**
*;;lacks;;## Needs you

= yard/briefs/standup.md
*;;has;;**What changed**
*;;has;;**What's going right**
*;;has;;**What's going wrong**
*;;has;;**What I'm doing next**
*;;lacks;;From you

= yard/briefs/verify.md
*;;has;;UNDECIDED
*;;has;;`spec_gap`

= yard/briefs/fix.md
*;;has;;UNDECIDED
*;;has;;`spec_gap`
# t-292: a fixer that answers "already fixed" quotes the verify's reason,
# shown under the finding, and says why it no longer holds (D-292-1).
*;;has;;Under a finding a verify kept open is that verify's file, line and reason (`why`)
*;;has;;If you answer that it is already fixed
*;;has;;quote the part of the verify's reason you answer, word for word, and say why it no longer holds
*;;has;;recorded as a smell
# As build.md below: only the changed code's tests, and builds through
# `yard slot run`.
*;;has;;Run only the tests for the code you changed
*;;has;;Do not run the whole suite.
*;;lacks;;The whole suite runs on main after merge
*;;lacks;;CI run after you finish
*;;has;;New behaviour gets a new or changed test.
*;;has;;If a test for your change also fails on main, say so in `check` and do not try to fix it.
*;;has;;It names each test you ran, with its command and result, and the test for any new behaviour
*;;has;;or fail only in a test that also fails on main, named in `check`.
*;;has;;as evidence it works
*;;has;;one test file or one named test
*;;has;;When you change a test file, run every test in that file, not a filtered subset.
*;;lacks;;runs the full suite
*;;has;;`yard slot run --

= yard/briefs/build.md
# docs/design/pipeline.md, P2: the build brief ends through `yard job end`
# with its three outcomes and asks for no `STATUS:` line.
*;;has;;`yard job end <outcome> --form <file>`
*;;has;;`done`
*;;has;;`question`
*;;has;;`blocked`
*;;has;;`changed`
*;;has;;`check`
*;;has;;`left_out`
*;;has;;`weakened`
*;;lacks;;STATUS:
# docs/design/pipeline.md section 5: the build and fix briefs ask for only
# the changed code's tests and leave the whole suite to the local check and
# CI. t-553: the handoff's `check`, which becomes the PR body's How to check,
# names each test run and the test for new behaviour, and a test that also
# fails on main is named, not fixed.
*;;has;;Run only the tests for the code you changed
*;;has;;Do not run the whole suite.
*;;lacks;;The whole suite runs on main after merge
*;;lacks;;CI run after you finish
*;;has;;New behaviour gets a new or changed test.
*;;has;;If a test for your change also fails on main, say so in `check` and do not try to fix it.
*;;has;;It names each test you ran, with its command and result, and the test for any new behaviour
*;;has;;or fail only in a test that also fails on main, named in `check`.
*;;has;;as evidence it works
*;;has;;one test file or one named test
*;;has;;When you change a test file, run every test in that file, not a filtered subset.
*;;lacks;;runs the full suite
# A job that builds runs each build through `yard slot run`, so it holds a
# build slot only while it builds (repos.md section 3).
*;;has;;`yard slot run --

= yard/briefs/merge.md
# A merge repair is a rare job with one narrow instruction: its brief stays
# short around the ticket and names every placeholder. The way to end, which
# every author brief shares, is not counted.
*;;has;;{{brief}}
*;;has;;{{main}}
*;;has;;{{files}}
*;;has;;{{ticket}}
*;;has;;Do not delegate further.
upto:## How to end;;words<;;150
*;;has;;`yard slot run --

# The question brief carries the description check of
# docs/design/descriptions.md section 3 word for word, and asks for it in the
# form's `description`. The task supplement is sent with it, not a second copy.
= yard/docs/design/descriptions.md
*;;has;;> Does the ticket say

= yard/briefs/questions.md
*;;carries;;yard/docs/design/descriptions.md;;> Does the ticket say
*;;has;;`description`: `ok`, `problem`, `after` or `problem,after`

# When to post: the activation preamble says it short and `yard guide
# channel` in full: post only when you add something; `--ask` is for a role
# that must act or answer, else `--fyi`; a reply to a role's question reaches
# it unnamed; ask one question (console-api.md, the board).
= yard/briefs/activation.md
*;;has;;Post only to add something.
*;;has;;`--ask` a role only to act or answer, else `--fyi`

= yard/briefs/guides.md
from:Post only when you add something.;;contains;;1;;Do not acknowledge
from:Post only when you add something.;;contains;;1;;`--ask` a role only to act or answer
from:Post only when you add something.;;contains;;1;;else `--fyi`
from:Post only when you add something.;;contains;;1;;a reply to a role's question reaches it unnamed
from:Post only when you add something.;;contains;;1;;one question
EOF
}

# Each fixture under tests/fixtures/github is served by a test in replay.rs,
# which names it in quotes.
check_fixtures() {
  src=yard/src/ports/github/live/tests/replay.rs
  if ! grep -qxF "$src" "$list"; then
    echo "$src:1: missing"
    return 1
  fi
  grep '^yard/tests/fixtures/github/[^/]*$' "$list" >"$scratch/fixtures"
  if [ ! -s "$scratch/fixtures" ]; then
    echo "yard/tests/fixtures/github:1: no fixtures: the directory is missing or empty"
    return 1
  fi
  awk -v src="$src" '
    FILENAME == src { code = code "\n" $0; next }
    {
      name = $0
      sub(/.*\//, "", name)
      if (!index(code, "\"" name "\"")) {
        printf "%s:1: no test in %s replays it (none names \"%s\")\n", $0, src, name
        failed = 1
      }
    }
    END { exit failed }
  ' "$src" "$scratch/fixtures"
}

# The hermetic check also runs the literal-main source scan: live lane checks
# already select this check, and both scanners must read the current checkout.
check_hermetic() {
  out=$(bash yard/scripts/hermetic.sh yard 2>&1)
  hermetic_status=$?
  [ -n "$out" ] && printf '%s\n' "$out" | sed 's|^\([^ :]*\.rs:[0-9]*:\)|yard/\1|'
  python3 -B yard/scripts/literal-main.py || hermetic_status=$?
  python3 -B yard/scripts/ticket-history.py || hermetic_status=$?
  return "$hermetic_status"
}

# Each package of the workspace's normal graph, and again of its build graph,
# with its features, as `cargo tree` resolves them for every target without
# dev-dependencies and with them; a package the two list with different
# features fails, named once per difference as `yard/Cargo.toml:1: <package>:
# ...`. The normal and the build graph are compared apart, so a row one has
# cannot hide a change in the other. A package only dev-dependencies bring is
# not compared.
check_features() {
  features_status=0
  for kind in normal build; do
    for edges in "$kind" "$kind,dev"; do
      (cd yard && "${CARGO:-cargo}" tree --workspace --prefix none --target all \
        -e "$edges" -f '{p}|{f}') >"$scratch/tree-$edges" 2>"$scratch/tree-err" || {
        cat "$scratch/tree-err"
        echo "yard/Cargo.toml:1: cargo tree -e $edges failed"
        return 1
      }
    done
    awk -v kind="$kind" '
      { sub(/ \(\*\)$/, "") ; sub(/ \(proc-macro\)/, "") }
      FILENAME == ARGV[1] { normal[$0] = 1; split($0, p, "|"); innormal[p[1]] = 1; next }
      {
        split($0, p, "|")
        if (!(p[1] in innormal) || ($0 in normal) || seen[$0]++) next
        printf "yard/Cargo.toml:1: %s: features with dev-dependencies are [%s], not as the %s build has them; turn them on in [dependencies]\n", p[1], p[2], kind
        failed = 1
      }
      END { exit failed }
    ' "$scratch/tree-$kind" "$scratch/tree-$kind,dev" || features_status=1
  done
  return "$features_status"
}

# yard pins the Rust version the app pins (docs/design/app.md, The toolkit).
check_toolchain() {
  channel_of() {
    sed -n 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$1"
  }
  yard_channel=$(channel_of yard/rust-toolchain.toml)
  app_channel=$(channel_of app/rust-toolchain.toml)
  [ -n "$app_channel" ] && [ "$yard_channel" = "$app_channel" ] && return 0
  echo "yard/rust-toolchain.toml:1: channel is [$yard_channel], app/rust-toolchain.toml's is [$app_channel]; pin both to one version"
  return 1
}

failed=""
for name in $checks; do
  start=$(now_ms)
  status=0
  case $name in
    merge-check) check_merge_check || status=$? ;;
    leak-scan) check_leak_scan || status=$? ;;
    deploy) check_deploy || status=$? ;;
    release) python3 yard/scripts/check-release-workflow.py .github/workflows/yard.yml || status=$? ;;
    briefs) check_briefs || status=$? ;;
    fixtures) check_fixtures || status=$? ;;
    hermetic) check_hermetic || status=$? ;;
    features) check_features || status=$? ;;
    toolchain) check_toolchain || status=$? ;;
  esac
  ms=$(($(now_ms) - start))
  result=ok
  if [ "$status" -ne 0 ]; then
    result="FAILED (exit $status)"
    failed="$failed scan:$name"
  fi
  printf 'repo-checks.sh: %s: %s, %d.%02d s\n' "$name" "$result" $((ms / 1000)) $((ms % 1000 / 10))
done
if [ -n "$failed" ]; then
  echo "repo-checks.sh: failed:$failed"
  exit 1
fi
echo "repo-checks.sh: all passed"
