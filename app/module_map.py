#!/usr/bin/env python3
"""Maps the app's modules and what refers to what, for yard/docs/design/app-crates.md, section 2.

    python3 app/module_map.py                 the working tree
    python3 app/module_map.py --at 2dd61263c  app/src at a commit

It prints the cycles, each module's lines and references, the names other modules take from it,
and the references between target layers. It reads text and compiles nothing.

How a reference is found and counted:
1. Test code is left out: files TEST matches, and items under `#[cfg(test)]` or `#[cfg(all(test, ..))]`.
   `src/bin` and `main.rs` refer to nothing here. Comments, strings and chars are blanked first.
2. A module is a file: `ui/thread.rs` and `ui/thread/x.rs` are `ui::thread` and `ui::thread::x`.
3. Two forms are searched: each leaf of a `use` tree, and each `a::b` path elsewhere. A path is
   followed from `crate`, `super`, `self`, a child module, or a module a `use` brought in, down
   the longest run of module names; the next name is the item. Any other path is another crate's
   or a type's, and is not counted.
4. A `use` of an item counts once. A `use` of a module counts nothing itself: each `module::item`
   path through it counts once. A name used bare after its `use`, a method call or a field is not
   counted. A glob counts once, with the item `*`. `pub(in crate::ui)` counts as a reference to
   `ui`, shown as `(visibility)`: it too must change before the module can leave the crate.
5. References are then summed by top-level module (`ui::thread`, `client`); those within one are
   dropped from the cycles and names. The layer table sums references between files, so its
   diagonal holds those inside a layer. Cycles are the strongly connected components.
"""
import argparse
import collections
import io
import os
import re
import subprocess
import sys
import tarfile

APP = os.path.dirname(os.path.abspath(__file__))
TEST = re.compile(
    r"(^|/)(tests|ui_tests|fixtures|live_tests)(/|\.rs$)|_tests?\.rs$"
    r"|(^|/)(qa|shots|access_walk|fixture_audit)\.rs$"
)

# The target layers, lowest first. A `ui` module not named is in `screens`; any other, in `app`.
LAYERS = {
    "client": "client push_key address time profile bundle",
    "rules": "ui::lines ui::link_cut ui::display_names ui::emoji ui::last ui::page_cache"
    " ui::row_text ui::pull",
    "device": "platform ended pictures prefs flags",
    "draw": "ui::icons ui::theme ui::card ui::dialog_surface ui::text_size ui::page ui::tables"
    " ui::code ui::mark ui::rich ui::split ui::tabbed",
    "core": "ui ui::nav ui::places ui::links ui::signin ui::measure",
    "talk": "ui::thread ui::channel ui::conversation ui::post_actions ui::cards ui::owner_cards"
    " ui::answers ui::image ui::compose ui::phone_box ui::mac_box ui::attach ui::model_pick"
    " ui::moved ui::hide ui::destination_picker ui::new_thread",
    "screens": "",
    "app": "ui::layout ui::mac ui::bar ui::notify ui::page_viewer web",
}
LAYER_OF = {m: layer for layer, ms in LAYERS.items() for m in ms.split()}


def read(commit):
    """Each `.rs` file under `app/src`, by its path there."""
    if commit:
        tar = subprocess.run(
            ["git", "archive", commit, "src"], cwd=APP, check=True, capture_output=True
        ).stdout
        with tarfile.open(fileobj=io.BytesIO(tar)) as t:
            files = {
                m.name[len("src/"):]: t.extractfile(m).read().decode()
                for m in t
                if m.isfile() and m.name.endswith(".rs")
            }
        return dict(sorted(files.items()))
    root = os.path.join(APP, "src")
    files = {}
    for d, _, names in os.walk(root):
        for f in names:
            if f.endswith(".rs"):
                with open(os.path.join(d, f), encoding="utf-8") as h:
                    files[os.path.relpath(os.path.join(d, f), root)] = h.read()
    return dict(sorted(files.items()))


def strip(s):
    """`s` with comments, strings and chars blanked."""
    out, i, n = [], 0, len(s)
    while i < n:
        if s.startswith("//", i):
            j = s.find("\n", i)
            i = n if j < 0 else j
            continue
        if s.startswith("/*", i):
            i = s.find("*/", i) + 2
            continue
        raw = None
        if s[i] in "br" and (i == 0 or not (s[i - 1].isalnum() or s[i - 1] == "_")):
            raw = re.match(r'b?r(#*)"', s[i:i + 8])
        if raw:
            end = s.find('"' + raw.group(1), i + raw.end())
            out.append('""' + "\n" * s[i:end].count("\n"))
            i = end + 1 + len(raw.group(1))
            continue
        if s[i] == '"':
            j = i + 1
            while s[j] != '"':
                j += 2 if s[j] == "\\" else 1
            out.append('""' + "\n" * s[i:j].count("\n"))
            i = j + 1
            continue
        if s[i] == "'":
            char = re.match(r"'(\\.[^']*|[^'\\])'", s[i:i + 14])
            if char:
                out.append("' '")
                i += char.end()
                continue
        out.append(s[i])
        i += 1
    return "".join(out)


def untest(s):
    """`s` without its test-only items."""
    while True:
        m = re.search(r"#\[cfg\((test|all\(test[^\]]*)\)\]", s)
        if not m:
            return s
        i, depth = m.end(), 0
        while attr := re.match(r"\s*#\[[^\]]*\]", s[i:]):
            i += attr.end()
        while i < len(s):
            c = s[i]
            if c in "{([":
                depth += 1
            elif c in "})]":
                depth -= 1
                if depth < 0:
                    break
                if depth == 0 and c == "}":
                    i += 1
                    break
            elif c in ";," and depth == 0:
                i += 1
                break
            i += 1
        s = s[:m.start()] + " " + s[i:]


def module(path):
    path = path[:-len(".rs")]
    return () if path in ("lib", "main") else tuple(path.split("/"))


def leaves(tree):
    """The paths of a `use` tree."""
    tree = tree.strip()
    m = re.match(r"^([\w:]*?)(?:::)?\{(.*)\}$", tree, re.S)
    if not m:
        return [[x.strip() for x in re.sub(r"\s+as\s+\w+", "", tree).split("::")]]
    prefix, found, depth, part = [x for x in m.group(1).split("::") if x], [], 0, ""
    for c in m.group(2) + ",":
        if c == "," and depth == 0:
            if part.strip():
                found += [prefix + leaf for leaf in leaves(part)]
            part = ""
        else:
            depth += (c == "{") - (c == "}")
            part += c
    return found


def references(files):
    """For each module, a count of (module, item) it refers to outside itself."""
    mods = {module(p) for p in files}
    refs = collections.defaultdict(collections.Counter)

    def follow(base, path):
        while path and base + (path[0],) in mods:
            base, path = base + (path[0],), path[1:]
        return base, (path[0] if path else None)

    def resolve(path, here):
        if path[0] == "crate":
            return follow((), path[1:])
        if path[0] == "super":
            base = here
            while path and path[0] == "super":
                base, path = base[:-1], path[1:]
            return follow(base, path)
        if path[0] == "self":
            return follow(here, path[1:])
        return follow(here, path) if here + (path[0],) in mods else None

    for p, s in files.items():
        if p.startswith("bin/") or p == "main.rs" or TEST.search(p):
            continue
        s, here, names = untest(strip(s)), module(p), {}

        def add(target):
            if target and target[0] != here:
                refs[here][target] += 1

        for m in re.finditer(r"\buse\s+([^;]+);", s):
            for path in leaves(m.group(1)):
                if path[-1] == "self":
                    path = path[:-1]
                target = resolve(path, here)
                if target and target[1] is None:
                    names[path[-1]] = target[0]
                else:
                    add(target)
        for m in re.finditer(r"(?<![\w:.])((?:\w+::)+\w+)", re.sub(r"\buse\s+[^;]+;", "", s)):
            path = m.group(1).split("::")
            if path[0] in names:
                add(follow(names[path[0]], path[1:]))
            else:
                add(resolve(path, here))
    return refs


def top(m):
    return "::".join(m[:2] if m[:1] == ("ui",) else m[:1]) or "lib"


def layer(name):
    return LAYER_OF.get(name, "screens" if name.startswith("ui::") else "app")


def cycles(graph, nodes):
    """The strongly connected components (Tarjan)."""
    index, low, stack, on, found = {}, {}, [], set(), []

    def visit(v):
        index[v] = low[v] = len(index)
        stack.append(v)
        on.add(v)
        for w in graph.get(v, ()):
            if w not in index:
                visit(w)
                low[v] = min(low[v], low[w])
            elif w in on:
                low[v] = min(low[v], index[w])
        if low[v] == index[v]:
            part = []
            while not part or part[-1] != v:
                part.append(stack.pop())
                on.discard(part[-1])
            found.append(sorted(part))

    for v in sorted(nodes):
        if v not in index:
            visit(v)
    return sorted(found, key=len, reverse=True)


def main():
    args = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    args.add_argument("--at", metavar="COMMIT", help="read app/src at this commit")
    files = read(args.parse_args().at)
    sys.setrecursionlimit(10000)

    live, whole = collections.Counter(), collections.Counter()
    for p, s in files.items():
        name = top(module(p))
        whole[name] += s.count("\n")
        live[name] += 0 if TEST.search(p) else untest(s).count("\n")

    graph = collections.defaultdict(collections.Counter)
    taken = collections.defaultdict(collections.Counter)
    between = collections.Counter()
    for a, targets in references(files).items():
        for (b, item), n in targets.items():
            if b:
                between[layer(top(a)), layer(top(b))] += n
            if top(a) != top(b):
                graph[top(a)][top(b)] += n
                inside = b[2 if b[:1] == ("ui",) else 1:]
                taken[top(b)]["::".join(inside + (item or "(visibility)",))] += n

    print(f"Lines: {sum(whole.values())}, of which production {sum(live.values())}\n")
    print("Cycles (modules, production lines, names)")
    for part in cycles(graph, whole):
        if len(part) > 1:
            print(len(part), sum(live[m] for m in part), " ".join(part))
    used_by = collections.Counter(b for targets in graph.values() for b in targets)
    print("\nModules (production lines, all lines, modules that refer to it -> what it refers to)")
    for m in sorted(whole, key=lambda m: (-live[m], m)):
        to = " ".join(f"{b}:{n}" for b, n in graph[m].most_common())
        print(f"{m:24}{live[m]:7}{whole[m]:7}{used_by[m]:4} -> {to}")
    print("\nNames other modules take, most used first")
    for m, _ in used_by.most_common():
        print(f"{m}: " + ", ".join(f"{i} {n}" for i, n in taken[m].most_common(12)))
    print("\nLayers (production lines, all lines), then references from the row to the column")
    for a in LAYERS:
        ms = [m for m in whole if layer(m) == a]
        print(f"{a:9}{sum(live[m] for m in ms):7}{sum(whole[m] for m in ms):7}")
    print(" " * 9 + "".join(f"{b:>8}" for b in LAYERS))
    for a in LAYERS:
        print(f"{a:9}" + "".join(f"{between[a, b]:8}" for b in LAYERS))
    order = list(LAYERS)
    wrong = sum(n for (a, b), n in between.items() if order.index(a) < order.index(b))
    print(f"The wrong way (right of the diagonal): {wrong}")


if __name__ == "__main__":
    main()
