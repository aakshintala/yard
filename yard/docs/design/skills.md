# Design: skills pack

Status: built (t-3263).

A role can discover a method when it needs one, without loading the pack into
its session at startup. Yard, not a harness's own skills mechanism, serves the
text. Harnesses continue to start with their own skills disabled. This is the
first slice; skills on posts, the composer's `/`, skills per job type and an
app Skills page are separate work.

## Pack and refresh

The optional kept setting `[skills] repo = "<owner>/<name>"` names one GitHub
repository. It need not be in `[repos]`: yard files no tickets there and runs
nothing from it. A change takes effect at `yard config reload`.

Yardd keeps its own clone in its state directory and reads the default branch
at startup, on reload and every five minutes. Fetch uses a GitHub App token
scoped to that repository with `contents: read` alone. Other hosts ask yardd;
they do not need access to the repository. A version is a commit, and a read
uses the newest version yardd has read. The version is printed so later work
can pin a job to it.

Each root folder is a skill. Its `SKILL.md` has front matter with `name` and
`description`, and its name must equal the folder name. An unreadable or
missing `SKILL.md`, or a different name, leaves that folder out and names it
as a problem in the list; it does not fail the pack. Links in the tree are
never followed. A file over 256 KB is listed but not served.

A plain file at the root is no skill and is passed over. A link or another
repository there is named as a problem.

A failed fetch leaves the last version read available; the list says when
that was. A failure lasting an hour alerts the role in `alerts.host` once,
until recovery.

The clone is bare and never checked out: files are read from git by the ids
in the index, so no path a caller names is opened and a link is only an entry
that is refused. Both are in `skills/<owner>/<name>/` of the state directory:
`pack.git`, and `pack.json`, which holds the index of the version read, the
time of the last fetch that worked, and the failure since then with whether
it was alerted. A different `repo` has a folder of its own, so it never
serves the old one's skills. The fetch and the commands' reads each have a git
config of their own, so loading a skill during a fetch never takes away the
sign-in the fetch uses.

## Commands and access

Every role and admin may use these commands; a lane is refused until the slice
for job types. With no pack configured each command says so and exits nonzero.

- `yard skill list [<words>] [--json]` shows name, description, size in bytes
  and version. With words, every word must occur in the name or description,
  ignoring case. It also names invalid folders and the time of the last
  successful read after a fetch failure.
- `yard skill show <name>` prints `SKILL.md` in full followed by its other
  file names. `--file <path>` prints a named file instead. `--out <dir>`
  writes the whole folder to a new directory, keeping file modes, and refuses
  an existing destination. An unknown name names the closest ones. If the
  role's output cap would cut `show`, the output says so and names `--out`;
  it must not cut the result silently.

The size is that of `SKILL.md`, which is what loading the skill costs. The
cap is the role's `command_output_max_chars`, or the 8,000 characters
`briefs/activation.md` names. The notice is the first line, since a cut takes
the end. `--out` is written by the client on the caller's host: it asks for
the list, then for each file at the version the list gave, so a new version
in between is refused and never mixed. It names each file it did not write.

## Role brief

When configured, the activation brief tells a role to run `yard skill list
<words>`, then `yard skill show <name>`, when the owner names a skill or way
of working, or when starting work for which a method may exist. It does not
list the skills. When the pack contains `grilling` or `codebase-design`, the
corresponding method line names `yard skill show <name>` instead of the
built-in file; otherwise the built-in file remains. `splitting-work.md` stays
as it is. This is resolved when the brief is built, and its shared fixed part
remains the same bytes for every role. Without `[skills]` the brief remains
byte-identical to today's.
