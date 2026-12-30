# Design: one owner for each job, and the layers

One job in yard is often done by code in several places, so one change edits
many parts and rebuilds nearly everything. This document finds those jobs,
gives each one owner, and names the layers. It is a design: nothing in it is
built. The crate plan (t-3192) takes its layers from here; [crates.md](crates.md)
keeps the rules for when a crate may be extracted at all.

All counts and line numbers are at `a911f22ff9c6`. Every file and function that
holds a piece of a job is in [layers-inventory.md](layers-inventory.md), with
the search that found it. OPEN marks an undecided point, UNVERIFIED a claim
nobody has checked.

## 1. The short version

- 39% of merged changes to the service's code touch three or more parts. Of 20
  recent ones read, 12 were wide because of how the code is laid out and 8
  because the change was wide, 4 of those being moves that prepare the crates.
- The worst spreads are a command's rules (nine places), the wrappers around
  the job runner (eight copies of one interface), and permission checks (one
  pure function plus rules outside it).
- Rules that decide go into pure code that is given facts. Reading the store,
  running jobs and calling GitHub stay outside it.
- One edit to `yard/src` recompiles the whole `yard` library today, whatever
  it touches. Fewer files per change comes from the redesigns; fewer rebuilt
  crates comes only from the later split.
- First three pull requests: one rules table per command, no silent defaults
  on the runner interface, and one place that admits a caller (section 7).

## 2. The measurement

A **part** is a top-level module of `yard/src`: the first path component,
`.rs` dropped. A change is one first-parent commit on main in the 14 days to
`a911f22ff9c6`. Save this as `parts.py` and run it with `python3 -I` from the
repo root:

```python
import collections, itertools, re, subprocess
HEAD, SINCE = 'a911f22ff9c6', '2026-12-16T19:46:41Z'
TEST = re.compile(r'(^|/)(tests?|testing|testdata|store_integration|fake|fixtures)(/|\.rs$)|_tests?\.rs$')
log = subprocess.run(['git', 'log', '--first-parent', f'--since={SINCE}', '-M',
    '--format=@%h %s', '--name-only', HEAD], capture_output=True, text=True, check=True).stdout
changes = []
for line in log.splitlines():
    if line.startswith('@'):
        changes.append((line[1:], set()))
    elif line.startswith('yard/src/') and line.endswith('.rs') and not TEST.search(line):
        changes[-1][1].add(line.split('/')[2].removesuffix('.rs'))
touched = [c for c in changes if c[1]]
print(len(changes), 'landings;', len(touched), 'touch non-test Rust in yard/src')
print('parts per change', sorted(collections.Counter(len(p) for _, p in touched).items()))
print(collections.Counter(p for _, ps in touched for p in ps).most_common(12))
pairs = collections.Counter(q for _, ps in touched for q in itertools.combinations(sorted(ps), 2))
print(pairs.most_common(12))
for title, ps in [c for c in touched if len(c[1]) >= 3][:20]:
    print(title, sorted(ps))
```

Of 1,386 landings, 867 touch non-test Rust in `yard/src`.

| Parts touched | Changes | Share |
|---|---:|---:|
| 1 | 326 | 38% |
| 2 | 200 | 23% |
| 3 | 147 | 17% |
| 4 | 78 | 9% |
| 5 or more | 116 | 13% |

So 341 (39%) touch three or more. The ticket counted 343 and 321; the total is
the same and the small difference is which files count as test code (counting
the fakes gives 342 and 322).

| Pair | Changes | Pair | Changes |
|---|---:|---|---:|
| service, store | 217 | ports, service | 95 |
| cli, store | 155 | conductor, service | 86 |
| cli, service | 135 | conductor, ports | 84 |
| conductor, store | 101 | ports, store | 83 |
| dispatcher, service | 98 | config, store | 69 |
| dispatcher, store | 96 | cli, ports | 68 |

The ticket has 101 for ports and service. The likely reason for our 95 is the
fakes; UNVERIFIED. By part: store 446, service 361, cli 246, ports 224,
conductor 224, dispatcher 145, config 116, activations 84, worker 76, brief 60.

### Twenty wide changes, and why each was wide

Rule: the 20 most recent landings that touch three or more parts, none left
out. Each one's diff was opened and read, and is classed by what its code does,
not by its description. The functions that show it are in
[layers-changes.md](layers-changes.md), one entry per change. "Files" counts
non-test Rust in `yard/src`.

| Change | Files | Parts | Why it spread | What in the code shows it |
|---|---:|---:|---|---|
| #4916 | 71 | 7 | One rule in several places | About 30 callers each folded the event history; this change was the repair |
| #4925 | 25 | 3 | Wiring | `role list`, `role show` and `job list` pass six command lists; the read itself is one file |
| #4919 | 9 | 4 | Really wide | A new poster (`service/outside.rs`) with claim and finish states in the store |
| #4911 | 27 | 4 | Wiring | Two commands and an option listed in the CLI, authz, checks, deploy gate and console writes |
| #4914 | 10 | 4 | One rule in several places | "A hold with no repo is a role session's" is tested in three files |
| #4913 | 15 | 3 | A type passed through | `rerun_check` is forwarded by four wrappers and decided in two files |
| #4907 | 44 | 7 | One rule in several places | The same `access_only` test at callers in six parts |
| #4899 | 13 | 5 | A type passed through | `target_tool` is forwarded by the routers to one caller |
| #4828 | 18 | 7 | Really wide | A new kind of machine: start, stop, result, bill and retry |
| #4888 | 3 | 3 | One rule in several places | "A comment thread counts" is added to two separate thread rules |
| #4901 | 172 | 16 | Really wide: a move | Over half the removed lines are imports |
| #4893 | 19 | 7 | Really wide: a move | 489 of 518 removed lines come back unchanged elsewhere |
| #4887 | 31 | 4 | Really wide: a move | 230 of 315 removed lines come back unchanged elsewhere |
| #4886 | 11 | 5 | A type passed through | `send_durable` has a default and is forwarded by the routers and the pass |
| #4873 | 16 | 3 | Wiring | One command in six CLI and service lists; seven store files also ask if a post is such a question |
| #4870 | 6 | 3 | Wiring | One option removed from the form, two argument structs, the handler and the store |
| #4877 | 29 | 5 | Really wide: a move | Opening with a config leaves the store; its inputs become small types |
| #4840 | 9 | 4 | Really wide | A new reader (`dispatcher/role_logs.rs`) with a store state and an alert |
| #4874 | 12 | 3 | Really wide | A hold becomes one per machine, and the worker gains a message |
| #4856 | 9 | 4 | Wiring | One new check needs a config key, a row, a hold and a status line |

Totals: one rule in several places 4, a passed-through type 3, wiring 5, really
wide 8 (4 of them moves).

### How often each spread bites

For each job, changes in the window that touched at least two of the files or
directories that hold its core pieces, and three or more parts. These are upper bounds: a change may touch
two of the files for another reason, and one change counts in several rows.

| Job | Files counted | Changes |
|---|---|---:|
| A command | cli command, args, execute; authz; server and its checks | 62 |
| Permission | authz, server admission, store and settings checks, console tiers | 51 |
| The job runner | the interface, its live, remote, placed and role forms, the pass and the gate | 50 |
| When a role starts | activations, sweeps, commitments, fact triggers | 49 |
| Reasons in words | stop notices, cards, status, console words | 24 |
| What a role is told | brief, sends, status note, stand-up | 24 |
| A setting | config, settings, store settings, console settings | 18 |

## 3. The layers

A lower layer never names a higher one. "Never know" is the test in review.

| Layer | Holds | May depend on | May never know |
|---|---|---|---|
| 1. Contracts | Ids, events, rows, options, wire types, the clock's type; parsing a value and checking it is well formed | Nothing of yard's | Any rule about what a ticket, role or machine does next, any wording, how anything is stored |
| 2. Rules | Pure decisions: ticket rules and role rules, each given facts | Contracts | The store, a file, the time now, a runner, GitHub, a CLI command |
| 2. Words | Text for people, from typed values and rules' answers | Contracts, rules | Where the value came from, who asked |
| 2. Commands | What can be asked of yardd, what each command is allowed and does to a deploy | Contracts, rules | How it runs, its SQL, the console |
| 3. Config | The file, each setting's row, defaults, bounds | Contracts | Any rule, the store, the CLI, a running service |
| 3. Store | SQL, transactions, loading the facts a rule needs | Contracts, rules, words (saved text only) | Runners, GitHub, commands, config's file, who may ask |
| 3. Ports | The interfaces to git, the code host, runners and workers | Contracts | The store, config, any rule |
| 4. Adapters | Live and remote forms of the ports | Ports, config, contracts, `harness` | Any rule, the store |
| 5. Engine | Conductor and dispatcher: load facts, ask a rule, do it, record it | Store, ports, config, rules, words | Service, commands, the console, a concrete adapter |
| 5. Roles | Starts, briefs, sends: the same shape | Same as engine | Service, commands, the console, engine |
| 6. Service | Socket and console: who is calling, call the owner, answer | Engine, roles, store, ports, config, commands, rules, words | The CLI's parsing or printing, a concrete adapter |
| 6. CLI | Parse, send, print | Commands, words, config, ports | The store, engine, roles, service |
| 6. Worker | A machine's own process | Adapters, ports, config, commands (the wire type) | The store, service |
| 7. Yard | Builds the live parts and joins them | All | Nothing depends on it |

**Config, ports and adapters never depend on rules.** Rules change often, and
these three do not need them. What they take from today's code is types, value
formats and checks that a value is well formed: `config` uses `Shape`,
`ParkReason::ALL`, `TicketKind`, the pipeline file's loader, `parse_since` and
the authority and routing options; `ports` uses timestamps, `redact`, `scans`
and the job kinds. All of these go to `contracts`. Config checks that a pipeline
file is valid; it does not decide which step comes next. A rule that needs a
setting gets its value as a fact from the engine, roles, store or service.

**Deciding is apart from doing.** Every engine, role and service operation has
the same three steps: load facts, call a pure rule, act and record. A rule
returns a typed answer, never a sentence and never a `StoreError`. When the
answer must hold as the row is written (a claim, a start under a limit), the
store loads the facts and records the answer inside one transaction, and the
rule between them is still the pure one. That keeps `ticket-state.md`
section 5: persistence depends on the domain, not the other way round.

`yard/values` is already most of layers 1 and 2: `admission`, `position`,
`rounds`, `routing` and `authority` are pure. It mixes types with rules, so
it splits in two when crates are made.

### How this maps to crates.md

Its target graph stands, with three additions for t-3192 to take up:

1. **`rules`** above `contracts`. crates.md puts pure rules in `contracts`,
   which every crate depends on, so there an edit to a rule would rebuild
   everything. Above it, an edit to a rule rebuilds `rules`, `words`,
   `commands`, `store`, `engine`, `roles`, `service`, `cli`, `worker` and
   `yard`. It leaves `contracts`, `config`, `ports`, `adapters` and `harness`
   alone. That is the whole saving, and it holds only while no crate in the
   second list names `rules`. The worker and the CLI are in the first list only
   through `commands`. Start with one crate holding `ticket` and `role` modules
   that do not name each other; two crates only if a measurement asks for it.
2. **`words`** above `contracts` and `rules`, since it words a rule's answer
   (`Hold`). An edit to it rebuilds `words`, `store`, `engine`, `roles`,
   `service`, `cli` and `yard`, and not the rules, commands or worker.
3. **`commands`** above `contracts` and `rules`. crates.md has the CLI own its
   arguments and `contracts` own the wire types, but the wire type *is* the
   parsed command (`Request { command: Command, .. }`,
   `yard/src/service/server.rs:85`). A second enum of about 65 variants with a
   conversion would make every command wider. So the enum and its argument
   structs, `clap` derives included, move whole to `commands`; the CLI keeps
   the entry point, help printing, input files and output.

Store stays four libraries over one database, as crates.md says. This document
does not reopen its rule that nothing is extracted without a measured gain.

### Edges that break the layers today

File counts are of non-test files that name the other part; `crate::` text
search, so a grouped import can be missed.

| Edge | Files | What to do |
|---|---:|---|
| service to cli | 31 | `Command`, `Request` and `Output` go to `commands`; `reads_only` joins the rules table |
| dispatcher to service | 12 | Hold and gate types (`RedRun`, `Release`, `Need`) go down; `Shared` is passed in as the few values used |
| conductor to dispatcher | 7 | `unrooted_move` and the event names already live in `yard/values`; import them from there |
| cli to store, engine, service | 29, 12, 11 | Goes with local command execution leaving the CLI (crates.md) |
| worker to service | 5 | `Request`, `ask` and the size limits go to `commands` and ports |
| brief and activations to cli | 8 | `escape` and `word` go to words; `command_forms` to commands |
| activations, worker to `service::actor` | 2 or more | Kinds, key making and hashing go to rules |
| config to store, conductor, cli | 7, 4, 1 | Its option types go to contracts, as #4857 began |
| ports to store, worker, activations | 9, 7, 2 | Row types and the worker protocol go to contracts |

## 4. The jobs that are spread

Each entry says what the job decides, where its pieces are, a change that had
to touch them, the owner, the interface and what is deleted. Sections named
**A** to **I** are in the inventory and list every file and function. No single
recent change touched every listed file of a job; the change named is the one
that touched the most of its core pieces.

### 4.1 A command's rules (inventory A)

**Decides:** whether a command reads or writes, which name it claims to act
as, which path it names, whether it is accepted before a deploy is confirmed,
whether it wakes the dispatcher, and whether its permission check always
applies.

**Pieces:** 35 files take `Command` apart. Nine functions each match on it to
answer one of those questions: `reads_only` (`cli.rs:482`); `names_a_path`,
`claimed_name`, `wakes_dispatcher`, `refuse_reserved`, `adds_for_a_role` and
`uploads_a_file` (`service/server/checks.rs`); `needs_confirmed`
(`service/server/deploy_gate.rs:10`); `always_applied`
(`service/authz.rs:1282`). `needs_confirmed` and `names_a_path` name every
command on purpose, so the compiler asks about a new one. `reads_only` ends in
`_ => false`, so it does not.

**Change that touched them:** #4873 (asking before an outside post): the
command and its execution, authz, server checks, the deploy gate and the store.

**Owner:** `commands::rules`. It starts as `yard/src/cli/command_rules.rs`,
beside the enum, and moves with it.

```rust
pub struct CommandRules<'a> {
    pub access: Access,              // Read | Write
    pub before_deploy_kept: bool,
    pub claims: Option<&'a str>,     // the name it says it acts as
    pub path: Option<PathField>,
    pub wakes_dispatcher: bool,
    pub always_checked: bool,
}
/// One exhaustive match, one arm per command. No `_` arm.
pub fn rules(command: &Command) -> CommandRules<'_>;
```

**Deleted:** `reads_only`, `needs_confirmed`, `names_a_path`, `claimed_name`,
`wakes_dispatcher` and `always_applied`. The other three hold rules about the
caller and go in 4.2. An answer that depends on arguments
(`status` with a note is a write) stays in that command's arm.

**Not merged:** the clap structs, the handler and the SQL. They differ for
every command, and a table cannot hold them.

### 4.2 Permission and role checks (inventory B)

**Decides:** may this caller do this, on these facts.

**Pieces:** `authz::authorize` (`service/authz.rs:149`) is already pure over a
`Facts` trait. Around it, `Server::admit` (`service/server.rs:617`) holds more
rules: those applied under every `enforce` value for lanes, reviewers and the
owner's token, and "the name in the command must be the caller", with five
separate exceptions for `admin`. Further checks are in `settings::repo::owned`,
`store::settings::holds`, `store::role_placements::authorized`,
`store::entries::may_write_entry`, `store::review_trust`, and the `refusal`
functions of the improvement, stand-up and status-note runs. The console has
`signed_tier`. In all, 36 files define a function matching the search (some, as the inventory
notes, are other things of the same name), and 67 compare a name with the owner
or `admin`; most of those 67 are about whose thread it is, not permission.

**Change that touched them:** #4911 (role placement): authz, server, server
checks, the deploy gate, the console's passkey tier and a check in the store.

**Owner:** `commands::authority`.

```rust
pub enum Decision { Allow, Refuse { why: Refusal, always: bool } }
pub fn decide(caller: &Caller, command: &Command, facts: &impl Facts) -> Decision;
```

`admit` becomes: load the caller, call `decide`, then refuse, or log when the
refusal is not `always` and `enforce` is off. The exceptions for `admin` become
one function, `may_speak_for(caller, name, command)`.

**Deleted:** the rule bodies in `admit`; `refuse_reserved`, `adds_for_a_role`
and `uploads_a_file`; the three run-specific `refusal`
functions, as arms of `decide`; `store::role_placements::authorized` once its
facts are in `Facts`.

**Kept:** a check that must be true as the row is written (an entry's writer, a
review record's writer, a receipt) stays in the store's transaction. The
console's tiers stay too: they decide how strongly the owner must sign, which
is a different question.

### 4.3 The job runner's wrappers (inventory H)

**Decides:** which machine and tool serve a job, and whether it may start now.

**Pieces:** `JobRunner` (`ports/job_runner/mod.rs`) has about 42 methods, many
with a default answer. Eight production types implement it. Six mostly choose
another runner and pass the call on. Methods each writes out: `PlacedRouter` 37, `ReviewRouter` 33,
`FreshJobs` 30, `RoleRouter` 29, `LiveJobRunner` 28, `Gated` 26,
`RemoteJobRunner` 25, `RoleJobRunner` 23.

A wrapper that forgets a method compiles and answers with the default instead
of its inner runner. `FreshJobs` (`service/pass.rs:1085`) leaves out `ready`,
`target_tool`, `slot` and `finished_at`, among others. Whether any of these
gives a wrong answer today is UNVERIFIED; the first step below settles it.

**Change that touched them:** #4913 (rerun named failures): live, remote,
placed and role runners, the pass, the gate, and the worker. #4886 and #4899
did the same.

**Owner:** choosing is one job, running another.

```rust
/// Runs jobs on one machine. No default methods.
pub trait JobRunner { /* start, poll, stop, read, send, ... */ }
/// Chooses. Implemented once for live use, once by the fake.
pub trait Runners {
    fn for_start(&self, spec: &JobSpec) -> Result<Arc<dyn JobRunner>, PortError>;
    fn for_job(&self, key: &JobKey) -> Result<Arc<dyn JobRunner>, PortError>;
}
```

The gate is a check before `start`, not a runner: `gate.start(&runners, spec)`.
`FreshJobs`' difference, new config for starts and held config for running
jobs, is exactly `for_start` against `for_job`.

**Deleted:** the passing-on methods of `PlacedRouter`, `RoleRouter`,
`ReviewRouter`, `FreshJobs` and `Gated`. `LiveJobRunner`, `RemoteJobRunner` and
`RoleJobRunner`'s real behaviour stay. OPEN: `RoleJobRunner` both chooses and
runs; its pull request decides whether it is one runner or two.

[simplify-plan.md](simplify-plan.md) step 1, one construction of the gated
runner, goes before this.

### 4.4 When a role starts (inventory E)

**Decides:** which roles an event starts, whether a waiting start may run now,
and on which model.

**Pieces:** every start is written by one function
(`store/activations/wake.rs`, `queue_activation`), which is good. What decides
to call it is in 23 store files. Whether it may run is split between
`may_start` and `startable_activations_on` (`store/activations.rs`),
`activations_held_on`, `tool_check::holds`, and checks inside
`activations::start::start`, about 720 lines long. The model is chosen in
`activations/wake_model.rs`, `store/wake_models.rs` and `store/role_sweeps.rs`.

`may_start` (`store/activations.rs:645`) shows the mix: it compares a limit,
sums tokens in SQL, records the day's first refusal, and writes an alert card.

**Change that touched them:** #4856 (hold a tool's roles until its new version
is checked) and, for the model, #4379.

**Owner:** `rules::role`.

```rust
pub fn starts_from_post(post: &PostFacts) -> Vec<Start>;       // who, and why
pub fn may_start(facts: &StartFacts) -> StartVerdict;          // Start | Held(Hold) | Capped
pub fn model_need(reason: StartReason, facts: &WakeFacts) -> ModelNeed;
```

`Hold` is one enum in `rules`: limit, machine, tool, move, pause. The status text and
`yard activation` read it instead of working it out again. The store loads the
facts, calls the rule and records the answer in the transaction it has today.

**Deleted:** the decision parts of `may_start`, `activations_held_on`,
`holds`/`target_holds` and the model rules in the store; the alert moves to the
caller that records `Capped`.

**Kept:** the 23 places that notice something happened. Each sits in the
transaction of the thing it notices, so none is lost if yardd stops.

### 4.5 What a role is told (inventory F)

**Decides:** which facts go into a brief, in what order, and what is cut when
it is too long.

**Pieces:** `brief.rs` and `brief/`, `activations/brief.rs`, `briefs.rs`,
`sends.rs`, `store/brief_facts.rs`, and separate preambles in the status-note,
stand-up and improvement runs. `brief` files open the store while they write
text, so a change of wording and a change of query are the same file.

**Change that touched them:** #3100 (a reminder carries its ticket's facts):
brief, its reminders, the CLI, brief facts and commitments. #4361 (shared
charter briefs) touched the brief, activations, status note and improvement.

**Owner:** the roles layer, in two halves.

```rust
pub fn load(store: &Store, start: &Activation) -> Result<BriefFacts, StoreError>;
pub fn render(facts: &BriefFacts, room: Bytes) -> Brief;       // pure
```

**Deleted:** store reads inside the renderers, and `store::brief_facts::step_words`,
which goes over the whole event list again for words that the kept ticket state
and `position_labels` can give.

**Kept:** `briefs/` holds the words themselves; that already works.

### 4.6 A setting (inventory C)

**Decides:** a key's name, bounds, who may set it, when it takes effect and how
it is shown.

**Pieces:** 16 files on the shared path. For each key: a field and default
(`config/repo.rs` or `config.rs`), a row in `settings/keys.rs` for its bound, the
sentence `LIST` in the same file, which repeats every key by hand, a line in
`settings/view.rs`, sometimes a row in `RULES` (`settings/repo.rs`), and the
reader.

**Change that touched them:** #4614 (the global limit on started work): config,
its loading, keys, view, status and the store's reader. But #4512, a plain repo
limit, needed only five files, two of them its readers.

**Owner:** the config layer, one row per key.

```rust
pub struct Key {
    pub name: &'static str,
    pub scope: Scope,           // Global | Repo
    pub bound: Bound,
    pub set_by: SetBy,          // Role | Chief | FileOnly
    pub takes_effect: Effect,   // Live | AtStart
    pub show: fn(&Config, Option<&RepoName>) -> Value,
}
pub const KEYS: &[Key];
```

**Deleted:** `LIST`, `RULES`, the per-key arms of `view::shown`, and the
separate lists of keys for the console and for repos. Refusal text is made from
the row.

**Kept:** typed config fields with `serde` defaults. The gain is small, so this
comes late. [settings.md](settings.md) still owns which keys exist and who may
set them.

### 4.7 Whether yard acts on a repo (inventory D)

**Decides:** if a repo's tickets, main, issues and releases are worked on.

**Pieces:** 44 files name `access_only`, 22 of them in the dispatcher,
each with its own condition. They differ on a repo the config no longer names: most
go on, while `dispatcher/builds.rs:155` and `service/live_lanes.rs:353` skip
it. One gate finds the case by the end of a sentence
(`ends_with(": access_only")` in `service/gate/gated.rs`).

**Change that touched them:** #4907, which added the switch: 44 files.

**Owner:** config. [repos.md](repos.md) section 2 still owns what the switch
means.

```rust
pub enum RepoMode { Factory, AccessOnly, NotConfigured }
impl Config {
    pub fn repo_mode(&self, repo: &str) -> RepoMode;
    pub fn factory_repos(&self) -> impl Iterator<Item = (&str, &Repo)>;
}
```

Sweeps loop over `factory_repos()`, so a new sweep is right without knowing the
switch exists. A pause becomes a typed `rules::PauseReason::AccessOnly`; the
engine makes it from the mode, so `config` does not name `rules`.

**Deleted:** the direct reads of the field outside config, and the sentence
test. The callers that differ on `NotConfigured` keep today's answer, now in
view; whether they should agree is OPEN and not part of the redesign.

### 4.8 Text for people (inventory G)

**Decides:** how a reason, a time or a state reads.

**Pieces:** 83 files define a function that makes words or a line; most print
one thing for one screen and are fine. These are said more than once:

- **Why a ticket stopped:** `position_labels::park_reason` (typed),
  `console/tickets/words.rs::park_words`, `store/stop_notice.rs::next_line` and
  `other_cause`, and `store/parks.rs::park_headline`. The last three match on
  strings such as `"merge_conflict"`, so a new reason compiles without them.
- **How long ago:** `store/commitments/time.rs:183`,
  `service/deploy/rollback.rs:143` and `service/server/status.rs:1098`.
- **The first or last line of a text:** `one_line` in four
  files, `first_line` for plain text in two.
- **What step a ticket is at:** `position_labels` and `brief_facts::step_words`.

**Change that touched them:** #2533 (a new park for a role's plan review): the
rule, the CLI, the console, the park's headline and the stop notice.

**Owner:** `words`.

```rust
pub fn park(reason: ParkReason) -> ParkWords;   // short, headline, next: one exhaustive match
pub fn age(since: Duration, form: AgeForm) -> String;   // Words | Compact
pub fn first_line(text: &str) -> &str;
```

Text made when somebody reads moves up out of the store: the store returns rows,
and the service, CLI or role asks `words`. Text saved with a row, such as a stop
card, is still made in that transaction, so the store may call `words` for it.

**Deleted:** the string matches in `stop_notice.rs` and `parks.rs`, two of the
three ages, and the repeated line helpers.

**Kept:** "2d 4h" in the status table and "2 days" in a sentence: two forms
chosen by the caller. The rollback text's own rule (days only after 48 hours)
is kept as it is or dropped by its pull request; no change for users is
intended here.

### 4.9 A ticket's next step (inventory I)

Designed in t-3205
([#5056](https://github.com/aakshintala/yard/issues/5056)), and not here. That
ticket designs one function that is given everything known about a ticket and
returns its next step, and names its crate and layer. Its document will be
`yard/docs/design/next-step.md`; t-3192 reads it beside this one.

What that design can count on: the selector today is `position::next_step` in
`yard/values`; six files call it; the facts it needs come from the kept ticket
state ([ticket-state.md](ticket-state.md)). The layers here leave it room as a
rule in `rules::ticket` whose answer the engine acts on. Where t-3205 decides
otherwise, t-3205 wins.

## 5. Five common changes, today and after

Today `yard` is one library, so each of these recompiles all of it, and `yard`'s
tests with it; the binaries are linked again. A change in `yard/values` also
recompiles that crate first. "After" assumes both the redesign and the crates.
It is **projected** from the dependency table and not measured. File counts for
today are from the named change, and are not a promise for the next one.

| Change | Touched today, in the one crate `yard` | Touched after, by crate | Rebuilt after | Not rebuilt |
|---|---|---|---|---|
| 1. A command that saves something new | #4873: 16 files | 5 to 6 files: commands, store, service, cli | commands, store, engine, roles, service, cli, worker, yard | contracts, rules, words, config, ports, adapters |
| 2. A repo setting that turns something off | #4907: 44 files | 7 files: config, rules, words, engine, service | config, rules, and all that depend on either: words, commands, store, adapters, engine, roles, service, cli, worker, yard | contracts, ports |
| 3. A new reason to hold a role | #4856: 9 files | 7 files: config, rules, words, store, roles | as 2 | contracts, ports |
| 3b. The same with no new setting | none in the 20 | the same less config | rules, words, commands, store, engine, roles, service, cli, worker, yard | contracts, config, ports, adapters |
| 4. A new thing asked of a job's machine | #4913: 15 files | 7 files: contracts, ports, adapters, worker, service | all others, as the wire message is in contracts | harness |
| 5. Changed words on one screen | #4925: 25 files, with new data | 1 file: service or cli | service or cli, and yard | the rest |
| 5b. Changed words said in several places | | 1 file: words | words, store, engine, roles, service, cli, yard | contracts, rules, commands, config, ports, adapters, worker |

### The files, today and after

Today's paths are under `yard/src/` and are the change's non-test files. Paths
after are **planned**: the crate, then the file in its `src/`. t-3192 may rename
them. They show which owner in section 4 takes the edit.

**1. A command that saves something new (#4873)**

- Today, 16: `cli.rs`, `cli/{command,execute,outside}.rs`, `service/authz.rs`,
  `service/server/{checks,deploy_gate}.rs`, `store/{commitments,decision_life,mod,outside,sends,typed_answer}.rs`,
  `store/posts/{edits,rows,write}.rs`.
- After: `commands/outside.rs` (the variant and its arguments),
  `commands/rules.rs` (its arm: access, file field, deploy gate, permission),
  `store/outside.rs` (the SQL), `service/handlers/outside.rs` (the handler),
  `cli/print/outside.rs` (its output). A sixth, `store/posts/write.rs`, only
  when, as here, the command makes a new kind of question.
- Gone: the lists in `checks.rs`, `deploy_gate.rs`, `authz.rs` and `execute.rs`.
  The tests for this kind of question in the other store files go only if the
  kind is saved as a typed value; that is not one of the redesigns in section 7,
  so until then this example keeps up to six more store files.

**2. A repo setting that turns something off (#4907)**

- Today, 44: `cli/{execute,tickets}.rs`; `conductor/{drive,settings}.rs`,
  `conductor/drive/conditions.rs`; `config/repo.rs`; `dispatcher.rs`,
  `dispatcher/{admits,builds,ci_ends,fit,fix_first,gone_close,hand_ci,host_label,launch,main_read,main_waits,merge_stall,quarantine_read,release,reserve,run_waits,serving,shipped,upkeep,watch,workflow_alerts}.rs`;
  `service/{live_lanes,mod,pass,server}.rs`, `service/console/system.rs`,
  `service/gate/gated.rs`, `service/server/{commands,status}.rs`;
  `settings/opening.rs`; `store/{alerts,factory,filings,stale_parks,tickets}.rs`,
  `store/alerts/current.rs`, `store/stale_parks/backup.rs`.
- After: `config/repo.rs` (the field, `repo_mode`, `factory_repos`),
  `config/keys.rs` (its row), `rules/pause.rs` (its `PauseReason`),
  `words/pause.rs` (how it reads), `engine/dispatcher.rs` (the pass turns the
  mode into a pause), `service/handlers/ticket.rs` (refuses a new ticket),
  `service/status.rs` (shows the mode). The store is given the list of repos it
  may act on when it is opened, as `settings/opening.rs` gives it settings now.
- A setting that only sets a limit needs the first two and its one reader.

**3. A new reason to hold a role (#4856)**

- Today, 9: `activations.rs`, `activations/{start,tool_check}.rs`,
  `cli/activation.rs`, `config.rs`, `config/hosts.rs`,
  `store/{activations,mod,tool_checks}.rs`.
- After: `config/hosts.rs` (the key), `rules/role/start.rs` (the `Hold` variant
  and its arm in `may_start`), `words/hold.rs` (its line), `store/tool_checks.rs`
  (the rows), `store/activations.rs` (loads the new fact), `roles/tool_check.rs`
  (runs the check), `roles/tick.rs` (calls it).

**4. A new thing asked of a job's machine (#4913)**

- Today, 15: `ports/job_runner/{live,mod,placed,remote,role,test_report}.rs`,
  `ports/job_runner/live/{job_runner,launch,runner}.rs`,
  `service/{check_machines,pass}.rs`, `service/check_machines/evidence.rs`,
  `service/gate/gated.rs`, `worker/mod.rs`, `worker/runner/watch.rs`.
- After: `contracts/worker.rs` (the message), `ports/job_runner.rs` (the
  method), `adapters/job_runner/live.rs` and `adapters/job_runner/remote.rs`
  (its two real forms), `worker/runner/watch.rs` (the far end),
  `service/check_machines/evidence.rs` and `service/gate.rs` (the callers).
- Gone: the copies in `placed.rs`, `role.rs`, `pass.rs`, `gated.rs` and the
  review router in `remote.rs`, which only pass the call on.

**5. Changed words on a screen (#4925)**

- Today, 25: `cli.rs`, `cli/{activation,args,doctor,execute,lessons,roles}.rs`,
  `cli/doctor/role_machines.rs`; `service/{authz,tools}.rs`,
  `service/tools/reads.rs`, `service/console/{activity,roles,sessions,system,topics}.rs`,
  `service/server/{checks,deploy_gate,status}.rs`;
  `store/{activation_host,cards,mod,role_reads,session_log}.rs`,
  `store/activations/end.rs`.
- After, words on one screen: `service/console/roles.rs`, or
  `cli/print/roles.rs` for the terminal. Words said in several places, such as
  "remote placement disabled": `words/machines.rs`.
- After, #4925's new data as well: `commands/roles.rs`, `commands/rules.rs`,
  `store/role_reads.rs`, `service/handlers/roles.rs` and each screen that shows
  it (`service/console/{roles,sessions,system}.rs`, `cli/print/roles.rs`).

Three things to read from this. First, the gain in 2, 3 and 4 is in files, not
in crates: contracts, config and ports sit low, so they must change rarely.
Second, an edit to a rule alone (3b) still rebuilds ten crates of the fifteen,
because the store calls the rules inside its transactions and the wire type
carries them to the CLI and worker. That is the price of a start that cannot be
lost; what it saves is contracts, config, ports, adapters and `harness`. Third,
5 is the cheapest only when text for one screen stays in that screen's crate;
`words` is for text said in more than one place.

| Sits low, should change rarely | Sits high, may change daily |
|---|---|
| Ids, event rows, facts given to rules | Handlers, screens, printing |
| `JobRunner`, `Runners`, the GitHub and git interfaces | The live and remote forms behind them |
| `Config`'s shape and `RepoMode` | Which sweep runs when |
| `CommandRules`' fields, `Decision` | How a handler does its work |

The arms of the command table change often and sit in the middle; that is why
`commands` is its own crate and not part of contracts.

## 6. Spreads that are cheaper to leave

- **Arguments, handler and SQL of a command.** Three different jobs. Joining
  them would tie `clap` to the database.
- **Checks in the store's own transaction.** Moving "may this role write this
  entry" out would open a gap between check and write.
- **The console's writes beside the CLI's commands.** `Target`
  (`console/writes.rs`) matches every write exhaustively and picks how the
  owner signs. Joining the lists would give the CLI passkeys to think about.
- **The 23 places that queue a start.** See 4.4: each belongs to its event.
- **Typed config fields.** A generic map would save one line per key and lose
  the compiler's check on every reader.
- **Both ends of the worker protocol.** A message has a sender and a receiver;
  only its type should be shared.
- **Comparisons with the owner's name.** Most of the 67 files ask whose post or
  thread it is. Replacing them with a permission call would be wrong.
- **Several `holds` and `first_line` functions with other meanings.** A shared
  name is not a shared rule.
- **The large moves.** #4901, #4893, #4887 and #4877 were wide once. Moves need
  no redesign.

## 7. The redesigns, in order

Each row is one pull request that keeps behaviour. "Saved" is the count from
section 2, an upper bound that overlaps between rows. A redesign never shares a
pull request with a move of the same code.

| # | Redesign | Saved, at most | Risk | Must still pass |
|---|---|---|---|---|
| 1 | One rules table per command (4.1). First, a test that records today's answers for every command | 62 | Low: pure matches; the compiler and the recorded answers cover it | The recorded answers; `service::authz`; deploy-gate tests |
| 2 | No default methods on `JobRunner` (4.3): each wrapper writes or passes on every one | 50, with 9 and 10 | Low: a missing one is now a compile error. A default that was wrong becomes its own ticket, not a silent fix | `ports::job_runner`, `service::pass`, `service::gate` |
| 3 | One `decide` for permission (4.2), after 1 | 51 | Medium: it guards every write. Compare old and new over every caller kind and command before the old one goes | `service::authz`; socket and enforce tests |
| 4 | `RepoMode` and `factory_repos()`, used by the dispatcher (4.7) | 1 seen, 44 files wide | Low | The #4907 tests |
| 5 | The same in service, conductor, store and CLI; typed pause reason | with 4 | Low | The #4907 tests |
| 6 | Park reasons in one exhaustive match (4.8) | 24, with 7 | Low: text compared before and after | Stop-notice, card and console-ticket tests |
| 7 | One age and one set of line helpers | with 6 | Low | Status, commitment and rollback tests |
| 8 | Pure `may_start` with a typed `Hold` (4.4) | 49, with 11 | Medium: a wrong answer stops a role or overspends | `activations`, `store::activations` |
| 9 | `Runners` chooses; the pass and the gate stop being runners (4.3), after 2 and simplify-plan.md step 1 | with 2 | High: stops, slots and running jobs | End-to-end host, slot and restart tests |
| 10 | The placed, review and role routers become `Runners` | with 2 | High | The same, and the remote runner's tests |
| 11 | Who a post starts, and the model it needs, as rules (4.4) | with 8 | Medium | Wake, sweep and thread-move tests |
| 12 | Briefs load first, then render (4.5); one brief kind for each pull request if it is large | 24 | Medium: roles act on this text. Compare whole briefs | `brief`, `activations::brief` |
| 13 | One row per setting (4.6) | 18 | Low | `settings`, console settings |

Why this order: 1 comes first because it saves the most for the least risk, and
3 and the move of the commands both need it. 2 is early because it may uncover a
live fault. 9 and 10 save much, but can lose a running job, so they wait for 2 to
have shown what the wrappers really do. 13 is last because a plain setting is
already cheap.

If a redesign turns out to be more than one reviewer can read in a sitting, its
ticket splits it by caller, as 4 and 5 do.

### Which goes first, the redesign or the move

| Code | First | Why |
|---|---|---|
| Imports of `unrooted_move` and event names through dispatcher | Move | One line for each caller, no redesign needed; can go now |
| Option types config takes from store, conductor and CLI | Move | Types only |
| `Command`, `Request`, `Output` to `commands` | Redesign (1, 3) | Moving first would carry nine matches in three parts along |
| `authz` to `commands` | Redesign (3), then with the move above | It must stop reading `store` and `conductor` names |
| `JobRunner` to the ports crate | Redesign (2, 9, 10) | Afterwards the interface changes rarely, which a low crate needs |
| Start rules to `rules` | Redesign (8, 11) | The rule cannot leave the store while it runs SQL |
| Park words and ages to `words` | Redesign (6, 7) | Otherwise three copies move |
| Text made on reading, from store to service and CLI | Move, after 6 and 7 | The functions stay as they are |
| Briefs to the roles crate | Redesign (12) | Splits out the store reads |
| Settings rows to config | Redesign (13) | `settings/opening.rs` and `force.rs` read the store and stay above it |

## 8. How we will know

Run `parts.py` again over a 14-day window that starts after redesign 5. The
share of changes touching three or more parts should fall from 39%. The better
test is by kind: a new command should touch at most one rules file besides its
own arguments, handler and SQL, and a new sweep should not mention
`access_only`. If redesigns 1 to 5 land and a new command is as wide as before,
stop and look again before 9. Rebuild times are for the crate plan to measure;
[store-crate.md](store-crate.md) and [compile-memory.md](compile-memory.md) hold
the figures there are.

OPEN, for the tickets that build these: whether the callers in 4.7 should agree
on a repo no longer configured; whether `RoleJobRunner` is one thing or two;
whether `rules` is one crate or two.
