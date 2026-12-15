#!/usr/bin/env bash
# The hermetic test lint (t-707, DECISION-707-1). This comment owns the rule.
#
# Test code reaches the host only through the helpers in
# src/testing/hermetic.rs, so a test that passes here passes on a host whose
# environment differs:
#
#   - A test starts a child with `testing::command` (or `hermetic::command`),
#     never `Command::new`: the child gets an empty environment and only what
#     `command` sets, plus what the test names. Every spelling counts:
#     `Command :: new`, and `use std::process::Command as C`.
#   - A test makes scratch paths with `TempDir` or `temp_path`, never under
#     `std::env::temp_dir()`: those sit under one short root per test process,
#     so a Unix socket in them fits the 104 bytes macOS allows.
#   - A test reads only variables it sets: no `env::var`, `var_os`, `vars`,
#     `vars_os` or `temp_dir`, however spelled: a path with spaces in it, an
#     import by name, in braces or by glob, a rename of `env` or of the
#     function with `as`, and a name production code imports from `std::env`
#     that a test calls or imports through `super`.
#   - A `#[test]` sits in a `#[cfg(test)]` module, so the helpers beside it are
#     read as test code too.
#
# Test code is: every file under a `tests` dir or named `tests.rs`; every
# module declared under `#[cfg(test)]` (by its default path or a `#[path]`,
# inline modules around it followed), every module a test-code file declares
# in turn, and every file under a test-code module's own dir; and, in any
# other file, the item under a `#[cfg(test)]`, `#[cfg(all(test, ..))]`,
# `#[test]` or `#[tokio::test]` attribute. Comments and the inside of string
# and char literals are not code. A module is test code however deep under a
# test-only module it sits, so a helper never has to move to be checked
# (D-536-1). A `#[path]` in test code that loads a file outside the dirs
# checked below is itself a break: the lint could not see that file.
#
# Allowed: src/testing/hermetic.rs and src/testing/build_env_allow.rs, the one
# place test code reads the host; and a line that says `hermetic:` and why, or
# the line under one: a variable the test itself set for a child, or an
# opt-in switch for a test that needs the host.
#
# Checked: every .rs file under the src/ and tests/ dirs of each member of the
# workspace <dir>/Cargo.toml names, so a package added to the workspace is
# checked too.
#
# Usage: hermetic.sh [<dir>]
#   <dir>  the workspace, default: the dir above this script's (yard/).
# Prints `<path>:<line>: <what>` for each break, path from <dir>, then one
# summary line, and exits 1 on any break. Needs only bash and perl, no build:
# the lane check and PR CI run it next to file-size.sh, and the library test
# `testing::tests::test_code_reaches_the_host_only_through_the_helpers` runs
# it, so `cargo test` covers the rule with this one scanner.
set -euo pipefail

root="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
[ -f "$root/Cargo.toml" ] || { echo "hermetic.sh: no Cargo.toml in $root" >&2; exit 2; }
root="$(cd "$root" && pwd)"

# perl reads the program from stdin: macOS's bash 3.2 cannot parse this
# heredoc inside $(...).
exec perl - "$root" <<'PERL'
use strict;
use warnings;

my $root = shift @ARGV;
$root =~ s{/+$}{};

my @ALLOWED = ("src/testing/hermetic.rs", "src/testing/build_env_allow.rs");
my $READS = "a test reads only variables it sets";
my @RULES = (
    [qr/\bCommand(?:\s*::\s*new\b|\s+as\s)/a,
     "start a child with testing::command, which clears its environment"],
    [qr/\btemp_dir\s*\(\s*\)/a,
     "make scratch paths with testing::TempDir or testing::temp_path"],
    [qr/\benv\s*::\s*(?:var|var_os|vars|vars_os|temp_dir)\b/a, $READS],
    [qr/\buse\s[^;]*\benv\s*::\s*\{[^}]*\b(?:var|var_os|vars|vars_os|temp_dir)\b/a, $READS],
    [qr/\buse\s[^;]*\benv\s*::\s*\*/a, $READS],
    [qr/\benv\s+as\s/a, $READS],
);

sub slurp {
    my ($path) = @_;
    open(my $fh, '<:raw', $path) or die "hermetic.sh: read $path: $!\n";
    local $/;
    my $text = <$fh>;
    return defined $text ? $text : "";
}

# `path` with its `.` and `..` parts resolved, with no file access.
sub normalize {
    my ($path) = @_;
    my @out;
    for my $part (split m{/}, $path) {
        next if $part eq '' || $part eq '.';
        if ($part eq '..') { pop @out; } else { push @out, $part; }
    }
    return ($path =~ m{^/} ? '/' : '') . join('/', @out);
}

# The workspace members' src/ and tests/ dirs.
sub roots {
    my $toml = slurp("$root/Cargo.toml");
    my ($section) = $toml =~ /^\[workspace\]\s*\n(.*?)(?=^\[|\z)/ms;
    die "hermetic.sh: $root/Cargo.toml has no [workspace]\n" unless defined $section;
    my ($list) = $section =~ /^\s*members\s*=\s*\[(.*?)\]/ms;
    die "hermetic.sh: $root/Cargo.toml names no workspace members\n" unless defined $list;
    my @members = map { /^"(.*)"$/s ? $1 : /^'(.*)'$/s ? $1 : () }
        $list =~ /("[^"]*"|'[^']*')/g;
    die "hermetic.sh: $root/Cargo.toml names no workspace members\n" unless @members;
    my @dirs;
    for my $member (@members) {
        for my $sub ("src", "tests") {
            my $dir = normalize("$root/$member/$sub");
            push @dirs, $dir if -d $dir;
        }
    }
    return @dirs;
}

sub rust_files {
    my ($dir, $out) = @_;
    opendir(my $dh, $dir) or die "hermetic.sh: list $dir: $!\n";
    for my $name (sort grep { $_ ne '.' && $_ ne '..' } readdir $dh) {
        my $path = "$dir/$name";
        if (-d $path) { rust_files($path, $out); }
        elsif ($name =~ /\.rs$/) { push @$out, $path; }
    }
    closedir $dh;
}

sub is_ident { my ($c) = @_; return defined $c && $c =~ /^[A-Za-z0-9_]$/; }

# The end, one past the closing quote and hashes, of the raw string literal
# starting at `i`, if one does.
sub raw_string_end {
    my ($t, $i) = @_;
    my $j = $i + (substr($t, $i, 1) eq 'b' ? 2 : 1);
    my $hashes = 0;
    $hashes++ while $j + $hashes < length($t) && substr($t, $j + $hashes, 1) eq '#';
    $j += $hashes;
    return undef unless $j < length($t) && substr($t, $j, 1) eq '"';
    my $close = '"' . ('#' x $hashes);
    my $at = index($t, $close, $j + 1);
    return undef if $at < 0;
    return $at + length($close);
}

# `text` with every comment and the inside of every string and char literal
# turned to spaces, newlines kept: offsets and line numbers stay the text's.
sub code_only {
    my ($t) = @_;
    my $o = $t;
    my $n = length $t;
    my $blank = sub {
        my ($from, $to) = @_;
        $to = $n if $to > $n;
        return if $to <= $from;
        my $part = substr($o, $from, $to - $from);
        $part =~ tr/\n/ /c;
        substr($o, $from, $to - $from) = $part;
    };
    my $i = 0;
    while ($i < $n) {
        # Only these bytes start a comment or a literal.
        pos($t) = $i;
        $t =~ m{\G[^/"'rb]+}gc and $i = pos($t);
        last if $i >= $n;
        my $two = substr($t, $i, 2);
        my $c = substr($t, $i, 1);
        if ($two eq '//') {
            my $end = index($t, "\n", $i);
            $end = $n if $end < 0;
            $blank->($i, $end);
            $i = $end;
        } elsif ($two eq '/*') {
            my ($depth, $j) = (0, $n);
            pos($t) = $i;
            while ($t =~ m{/\*|\*/}g) {
                if ($& eq '/*') { $depth++; }
                elsif (--$depth == 0) { $j = pos($t); last; }
            }
            $blank->($i, $j);
            $i = $j;
        } elsif (($two eq 'r"' || $two eq 'r#' || $two eq 'br')
            && ($i == 0 || !is_ident(substr($t, $i - 1, 1)))
            && defined(raw_string_end($t, $i))) {
            my $end = raw_string_end($t, $i);
            $blank->($i + 1, $end);
            $i = $end;
        } elsif ($c eq '"') {
            pos($t) = $i + 1;
            $t =~ m{\G(?:[^"\\]+|\\.)*}gcs;
            my $j = pos($t);
            $blank->($i + 1, $j);
            $i = $j + 1;
        } elsif ($c eq "'") {
            # A char literal closes within a few bytes; a lifetime does not.
            my $close;
            if (substr($t, $i + 1, 1) eq '\\') {
                my $at = index($t, "'", $i + 3);
                $close = $at - $i if $at >= 0;
            } else {
                my $lead = $i + 1 < $n ? ord(substr($t, $i + 1, 1)) : 0;
                my $width = $lead < 0x80 ? 1 : $lead < 0xE0 ? 2 : $lead < 0xF0 ? 3 : 4;
                $close = 1 + $width if substr($t, $i + 1 + $width, 1) eq "'";
            }
            if (defined $close && $close <= 12) {
                $blank->($i + 1, $i + $close);
                $i += $close + 1;
            } else {
                $i++;
            }
        } else {
            $i++;
        }
    }
    return $o;
}

sub starts {
    my ($code, $re) = @_;
    my @at;
    while ($code =~ /$re/g) { push @at, $-[0]; }
    return @at;
}

# Each `#[cfg(test)]` (or `#[cfg(all(test, ..))]`) attribute's start.
sub cfg_test_attributes {
    return starts($_[0], qr/#\s*\[\s*cfg\s*\(\s*(?:all\s*\(\s*)?test\b/a);
}

# Each `#[test]` (or `#[tokio::test]`) attribute's start.
sub test_fn_attributes {
    return starts($_[0], qr/#\s*\[\s*(?:\w+\s*::\s*)*test\s*\]/a);
}

# The spans the items under the attributes at `starts` cover: from the
# attribute to the brace that closes the item's body, or to the `;` of an item
# without one, such as `mod tests;` or a `use`.
sub item_regions {
    my ($code, @starts) = @_;
    my @regions;
    START: for my $at (@starts) {
        for my $r (@regions) { next START if $at >= $r->[0] && $at < $r->[1]; }
        my $after = $at + 2;
        next if $after > length $code;
        pos($code) = $after;
        next unless $code =~ /\G[^{;]*([{;])/g;
        my $open = $-[1];
        if ($1 eq ';') { push @regions, [$at, $open + 1]; next; }
        my $depth = 0;
        pos($code) = $open;
        while ($code =~ /[{}]/g) {
            if ($& eq '{') { $depth++; }
            elsif (--$depth == 0) { push @regions, [$at, pos($code)]; last; }
        }
    }
    return @regions;
}

sub test_regions {
    my ($code) = @_;
    my @s = sort { $a <=> $b } (cfg_test_attributes($code), test_fn_attributes($code));
    return item_regions($code, @s);
}

# The offset of the item the attribute at `at` sits on: past it and any
# attribute that follows.
sub skip_attributes {
    my ($code, $i) = @_;
    my $n = length $code;
    while (1) {
        $i++ while $i < $n && substr($code, $i, 1) =~ /^[ \t\n\r\f]$/;
        return $i unless $i < $n && substr($code, $i, 1) eq '#';
        my $open = index($code, '[', $i);
        return $i if $open < 0;
        my ($depth, $end) = (0, $n);
        for (my $j = $open; $j < $n; $j++) {
            my $c = substr($code, $j, 1);
            if ($c eq '[') { $depth++; }
            elsif ($c eq ']') { $depth--; if ($depth == 0) { $end = $j + 1; last; } }
        }
        $i = $end;
    }
}

# The `#[cfg(test)]` attributes that sit on a `mod` item.
sub cfg_test_modules {
    my ($code) = @_;
    my $module = qr/\G(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+\w+\s*[{;]/a;
    return grep {
        pos($code) = skip_attributes($code, $_);
        $code =~ /$module/gc;
    } cfg_test_attributes($code);
}

# The names `code` imports from `std::env` that read the host, as each is
# called there: `use std::env::var;` gives `var`, `env::{vars_os as vo}` gives
# `vo`, a glob gives all of them.
sub env_aliases {
    my ($code) = @_;
    my @reads = qw(var var_os vars vars_os temp_dir);
    my %aliases;
    while ($code =~ /\buse\b[^;]*;/ga) {
        my $text = $&;
        next unless $text =~ /\benv\b/a;
        my $glob = $text =~ /\benv\s*::\s*\*/a;
        for my $name (@reads) {
            $aliases{$name} = 1 if $glob;
            while ($text =~ /\b\Q$name\E\b(\s+as\s+(\w+))?/ga) {
                my $alias = defined $2 ? $2 : $name;
                $aliases{$alias} = 1 unless $alias eq '_';
            }
        }
    }
    return sort keys %aliases;
}

sub line_of { my ($code, $at) = @_; return (substr($code, 0, $at) =~ tr/\n//); }

# Where each rule matches in `regions` of `code`, as [line from 0, what],
# none on or under a `hermetic:` line.
sub violations {
    my ($text, $code, @regions) = @_;
    my @lines = split /\n/, $text, -1;
    my @aliases = env_aliases($code);
    my @alias_rules;
    if (@aliases) {
        my $names = join('|', @aliases);
        @alias_rules = (qr/\b(?:$names)\s*\(/a, qr/\buse\s[^;]*\b(?:$names)\b/a);
    }
    my @found;
    for my $r (@regions) {
        my ($start, $end) = @$r;
        my $part = substr($code, $start, $end - $start);
        my @hits;
        for my $rule (@RULES) {
            my ($re, $why) = @$rule;
            while ($part =~ /$re/g) {
                my $at = $start + $-[0];
                (my $hit = $&) =~ s/\s+/ /g;
                push @hits, [$at, "`$hit`: $why"];
            }
        }
        for my $re (@alias_rules) {
            while ($part =~ /$re/g) {
                my $at = $start + $-[0];
                (my $hit = $&) =~ s/\(+$//;
                $hit =~ s/^\s+|\s+$//g;
                $hit =~ s/\s+/ /g;
                (my $before = substr($code, 0, $at)) =~ s/\s+$//;
                next if $before =~ /(?:\.|fn)$/;
                push @hits, [$at, "`$hit`: a name imported from std::env outside this test code; $READS"];
            }
        }
        for my $h (@hits) {
            my $line = line_of($code, $h->[0]);
            my $excused = ($lines[$line] // '') =~ /hermetic:/
                || ($line > 0 && ($lines[$line - 1] // '') =~ /hermetic:/);
            push @found, [$line, $h->[1]] unless $excused;
        }
    }
    return @found;
}

# The whole check on one file. `whole` is a file that is test code whole; in
# any other, test code is what sits under a test attribute, and a `#[test]`
# outside a `#[cfg(test)]` module is itself a break.
sub scan {
    my ($text, $code, $whole) = @_;
    return violations($text, $code, [0, length $code]) if $whole;
    my @found = violations($text, $code, test_regions($code));
    my @modules = item_regions($code, cfg_test_modules($code));
    AT: for my $at (test_fn_attributes($code)) {
        for my $m (@modules) { next AT if $at >= $m->[0] && $at < $m->[1]; }
        push @found, [line_of($code, $at),
            "a #[test] outside a #[cfg(test)] module: put it in one, so the helpers it calls are checked too"];
    }
    return @found;
}

# A module `mod name;` a file declares, as {name, path, test, inline}.
sub module_decls {
    my ($text, $code) = @_;
    my $attrs = qr/((?:#\s*\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?\bmod\s+(\w+)\s*/a;
    my @inline;
    while ($code =~ /$attrs\{/g) {
        my ($start, $a, $name) = ($-[0], $1, $2);
        my $p = pos($code);
        my @r = item_regions($code, $start);
        pos($code) = $p;
        next unless @r;
        push @inline, [$name, $r[-1][0], $r[-1][1], scalar(cfg_test_attributes($a)) > 0];
    }
    my @decls;
    while ($code =~ /$attrs;/g) {
        my ($at, $a, $name) = ($-[0], $1, $2);
        my $attrs_at = $-[1];
        my $written = substr($text, $attrs_at, $+[1] - $attrs_at);
        my ($path, $path_at);
        if ($written =~ /#\s*\[\s*path\s*=\s*(?:"([^"]*)"|r(#*)"(.*?)"\2)\s*\]/as) {
            $path = defined $1 ? $1 : $3;
            $path_at = $attrs_at + $-[0];
        } else {
            $path_at = $at;
        }
        my @around = grep { $at > $_->[1] && $at < $_->[2] } @inline;
        push @decls, {
            at => $path_at,
            name => $name,
            path => $path,
            test => scalar(cfg_test_attributes($a)) > 0 || scalar(grep { $_->[3] } @around) > 0,
            inline => [map { $_->[0] } @around],
        };
    }
    return @decls;
}

sub own_dir {
    my ($file) = @_;
    my ($dir, $stem) = $file =~ m{^(.*)/([^/]*?)(?:\.[^./]*)?$};
    return $dir if $stem eq 'mod' || $stem eq 'lib' || $stem eq 'main';
    (my $bare = $file) =~ s{\.[^./]*$}{};
    return $bare;
}

# The files that are test code whole.
sub test_files {
    my ($texts, $codes, @files) = @_;
    my %is_file = map { $_ => 1 } @files;
    my (@edges, %whole);
    for my $file (@files) {
        my ($parent) = $file =~ m{^(.*)/};
        for my $d (module_decls($texts->{$file}, $codes->{$file})) {
            my $child;
            if (defined $d->{path}) {
                my $base = @{$d->{inline}} ? join('/', own_dir($file), @{$d->{inline}}) : $parent;
                $child = $d->{path} =~ m{^/} ? normalize($d->{path}) : normalize("$base/$d->{path}");
            } else {
                my $dir = join('/', own_dir($file), @{$d->{inline}});
                my $flat = "$dir/$d->{name}.rs";
                my $nested = "$dir/$d->{name}/mod.rs";
                $child = ($is_file{$nested} && !$is_file{$flat}) ? $nested : $flat;
            }
            push @edges, [$file, $child, $d->{test}, $d->{path}, $d->{at}];
        }
        my $rel = substr($file, length($root) + 1);
        $whole{$file} = 1 if $file =~ m{/tests\.rs$} || "/$rel" =~ m{/tests/};
    }
    while (1) {
        my $before = keys %whole;
        for my $e (@edges) {
            $whole{$e->[1]} = 1 if $e->[2] || $whole{$e->[0]};
        }
        my @dirs = map { own_dir($_) . '/' } keys %whole;
        for my $file (@files) {
            next if $whole{$file};
            $whole{$file} = 1 if grep { index($file, $_) == 0 } @dirs;
        }
        return (\%whole, \@edges) if keys(%whole) == $before;
    }
}

# Each `#[path]` in test code that loads a file outside every checked dir, as
# [file, line from 0, what].
sub escapes {
    my ($codes, $whole, $edges, @dirs) = @_;
    my @found;
    for my $e (@$edges) {
        my ($file, $child, $test, $path, $at) = @$e;
        next unless defined $path && ($test || $whole->{$file});
        # From src/, the declaring member's own src/; from tests/, any checked dir.
        my ($mine) = grep { index($file, "$_/") == 0 } @dirs;
        my @ok = ($mine // '') =~ m{/tests$} ? @dirs : ($mine // ());
        next if grep { index($child, "$_/") == 0 } @ok;
        next if grep { $child eq "$root/$_" } @ALLOWED;   # the helper itself, shared by crates
        push @found, [$file, line_of($codes->{$file}, $at),
            "`#[path = \"$path\"]` loads a test module from outside the crate's src/, where this lint cannot check it: keep it under src/"];
    }
    return @found;
}

my @roots = roots();
my @files;
rust_files($_, \@files) for @roots;
my (%texts, %codes);
for my $file (@files) {
    $texts{$file} = slurp($file);
    $codes{$file} = code_only($texts{$file});
}
my ($whole_ref, $edges) = test_files(\%texts, \%codes, @files);
my %whole = %$whole_ref;
my %allowed = map { $_ => 1 } @ALLOWED;
my (%seen, @found);
my @breaks;
for my $file (@files) {
    my $rel = substr($file, length($root) + 1);
    next if $allowed{$rel};
    push @breaks, map { [$rel, @$_] } scan($texts{$file}, $codes{$file}, $whole{$file});
}
for my $v (escapes(\%codes, \%whole, $edges, @roots)) {
    push @breaks, [substr($v->[0], length($root) + 1), $v->[1], $v->[2]];
}
for my $v (@breaks) {
    my $out = sprintf("%s:%d: %s", $v->[0], $v->[1] + 1, $v->[2]);
    push @found, [$v->[0], $v->[1], $out] unless $seen{$out}++;
}
for my $f (sort { $a->[0] cmp $b->[0] || $a->[1] <=> $b->[1] || $a->[2] cmp $b->[2] } @found) {
    print "$f->[2]\n";
}
printf "hermetic.sh: %d files checked, %d breaks%s\n", scalar(@files), scalar(@found),
    @found ? "; test code reaches the host only through src/testing/hermetic.rs (see this script's header)" : "";
exit(@found ? 1 : 0);
PERL
