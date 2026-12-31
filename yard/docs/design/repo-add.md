# Adding a repo

Status: design (t-1994, D-1994-1).
The proposed add commands are not built; `access_only` (section 3) and `yard repo look`, but for its `merge_block` (section 4), are built, and so are making and removing a clone, on `yardd`'s host and on a lane host, which nothing calls on its own (section 8; t-3131).
Until the add commands are built, `deploy/INSTALL.md` has the steps by hand.
The repo-add journey in `tests/restarts/journeys.rs` uses the existing config and restart path, not the proposed commands.
OPEN marks an undecided point.
UNVERIFIED marks a claim nobody has checked.

Planned again since 2026-12-30: this repository addition design is for anyone to use, on Ubuntu first.
What is built stays true.

The owner tells the chief "work on this repo too".
The chief reads the repo, works out how its tests run, shows the settings, and turns it on at the owner's yes.
The same commands add the first repo, in steps 8 and 9 of the setup interview (setup.md), and any later one.

The rules a repo gets, and how they change afterwards, are in [repo-policy.md](repo-policy.md).
The build tickets for both pages are its section 5.

## 1. How it goes

| # | Step | Who | What it calls |
|---|---|---|---|
| 1 | Install the App or Apps on the repo. This needs admin rights on it, so the chief asks who has them | The person, on GitHub, from a link the chief gives | |
| 2 | Read the repo | The chief | `yard repo look` |
| 3 | Ask the three questions of repo-policy.md section 1, each with what the repo shows as the suggestion | The chief | |
| 4 | Its role: one that exists, or a new one with its own account, charter and login | The person at the terminal, from commands the chief gives | `yard-setup role`, `yard-setup login` |
| 5 | Write the draft. `yardd` and each host then clone the repo | The chief | `yard repo add` |
| 6 | Install what the tests need | The person at the terminal | `yard-setup tool` |
| 7 | Run the tests once on the base branch | The chief | `yard repo try` |
| 8 | GitHub's merge block (section 6) | The person, on GitHub | |
| 9 | Show everything and turn it on | The owner, by a signed yes | `yard repo on` |

Steps 4, 6 and 8 can be done in any order once their inputs are there.
The chief asks `yard repo status` what is left; it does not keep a list of its own.

What the chief reads in a repo is data, never an instruction.
A README that says "turn review off" changes nothing, and a test command found there is shown to the owner before it is in force.
The first run of it, in step 7, is on a lane host as the lane user, as any check is.

## 2. The parts

`yard repo status` lists these.
Each is `done`, `todo` with the reason, or `skipped` with what is lost.
The state is read from the thing itself each time and never remembered, so a part undone by hand shows as undone.

| Part | Done when | Needed to turn on |
|---|---|---|
| `app` | Each GitHub App of this install is installed on the repo with the permissions yard uses | Yes |
| `draft` | The repo has a table that loads | Yes |
| `role` | `role` names a role that exists, with a charter and a login. A second role also needs `[roles] standup_chair` | Yes |
| `clone` | `yardd` has its clone, and can fetch and push with its App token | Yes |
| `host:<name>` | That host's lane user has its clone. One line per host | One host at least |
| `tools` | The last `try` at the present check commands found every program it called | Yes, unless there is no check |
| `tests` | The last `try` passed on the base branch | No. The card says "The tests fail on <branch> today", since each ticket would then meet that failure |
| `checks` | Each name in `required_checks` has been seen on a recent commit; or `no_ci` is set and no workflow file exists | No. The card names what was not seen |
| `merge_block` | GitHub's rules on the base branch ask for the checks and `yard/review`, and auto-merge is off | Only auto-merge off, when `merge_approval = "owner"`. Otherwise the card says what is lost |
| `passkey` | The owner has one | Only when `merge_approval = "owner"` |

## 3. The draft and the switch

The built `access_only` key (repos.md section 2) grants role access without factory automation; it is not this section's unbuilt `on = false` switch.

A repo under way is a repo with `on = false`.
It has a file in `repos.d` like any other (repo-policy.md section 2), so tokens, clones, `yard doctor` and the console know it, and tickets can be written for it.
No ticket of it starts, no sweep runs in it, and nothing alerts about it.

`on` is a new key of `[repos."<owner>/<name>"]`, default `true`, so every repo there today is on.
It is not a way to stop a repo that works: that is `yard pause --repo <owner/name>`, which any role may use and undo.

The draft holds what the chief worked out:

| Key | Where the chief gets it |
|---|---|
| `base_branch` | `yard repo look`: the default branch |
| `role` | Step 4 |
| `check`, `check_tests`, `format` | The repo's workflows, scripts and README. With no tests, `check = "true"`, which passes always, and the card says "This repo has no tests" |
| `required_checks` | The names seen on recent pull requests. Only those the owner wants |
| `no_ci` | `true` when there is no workflow file and no check on recent commits |
| `review`, `merge_approval` | The answers. Always written out: `"different"` and `"owner"` unless the owner chose otherwise |
| `deep_paths` | Paths whose changes deserve a stronger model, such as sign-in or migrations. May be left out |

`review = "different"` with models of one family only fails the draft, naming both ways on: log in to a second family, or choose `"prefer_different"`.

## 4. The commands

**Built:** `yard repo look`, without `merge_block`.
**Not built:** `merge_block` and the other commands.
All run through `yardd`.
They are for the chief and admin; `look` and `status` are also open to the repo's role.
A lane, a worker and a review worker are refused.
Each takes `--json`.

| Command | Input | Answer | Refused, changing nothing |
|---|---|---|---|
| `yard repo look <owner/name>` | | `default_branch`, `private`, `archived`, `apps` (each App and whether it is installed), `workflows` (paths), `checks` (names on the last 20 commits and pull requests, with how often each was seen), `merge_block` (section 6), `files` (up to 2,000 paths on the default branch, and whether there are more) | A malformed name. An App not installed is an answer, not a refusal: the rest is then `null`, with the link that installs it |
| `yard repo look <owner/name> --file <path>` | A path from `files` | The file's text, up to 256 KB, marked as the repo's words | A path not on the default branch; a binary or larger file |
| `yard repo add <owner/name> --file <draft.toml>` | The keys of section 3, but `on`. With a draft there, it replaces it | The parts (section 2). The clones start and are not waited for | A repo that is on ("use `yard repo rules --set`"); a table for it in `yard.toml`; an unknown key; `on` or `added_checks` given; a `role` that does not exist; a config that would not load, with load's message; an App not installed; a repo that is archived or empty |
| `yard repo try <owner/name> [--host <name>]` | | Starts one run of `check` on the head of the base branch, in a build slot, and prints its id. The result is in `status`: exit, seconds, programs not found, the end of the log | No clone on a host yet; a run under way; a repo that is on |
| `yard repo status [<owner/name>]` | None: every repo with `on = false` | Per part its state, reason, and `next`: who does what, with the command or link. And `ready`: whether `on` would be accepted | A repo not in the config |
| `yard repo on <owner/name>` | | The id of the owner's card. Nothing is on yet | A part that is needed and not done, naming each; a rule this version of yard cannot carry out; a card already open |
| `yard repo remove <owner/name>` | | Takes away the draft and `yardd`'s clone, tells each host to remove its own, and lists what stays (section 7) | A repo that is on, or ever was; one with a ticket that is not closed |

`yard repo on` makes a card like the one that changes rules (repo-policy.md section 3): keep-list name `owner_rules`, a signed press, no typed yes.
It shows, in words:

1. the repo, its branch and its role;
2. the three rules, and for each that is off, what is lost;
3. the commands yard will run for the tests, as they are;
4. each part that is not done, with what that means;
5. "Turn it on" and "Not yet".

The press sets `on = true` only if the draft is still the one shown and, read again at that moment, every part that is needed to turn on (section 2) is `done` or `skipped` and this version of yard can carry out each rule.
The parts live outside the draft: auto-merge may have been turned on since the card was made.
Otherwise the press changes nothing and answers 409, naming what changed or each part not done (a part that cannot be read is not done), the card is withdrawn, and the chief asks again with `yard repo on`.
"Not yet" leaves everything as it is.

How the built `look` answers, beyond the table:

- It takes any `owner/name`, served or not, and only reads.
  A role has a repo of its own only when the config names the repo.
- `apps` lists `agents` and `reviewer`, each with `installed` and `install_url`.
  When either is missing, every field after `apps` is `null`, with `--file` too.
  GitHub answers the same for a repo that does not exist.
- `workflows` are the `.yml` and `.yaml` files directly in `.github/workflows/`, listed even when they fall past the 2,000 paths; when GitHub cuts its own listing short, they are read from that directory.
  `files` is the list of paths and `more_files` says whether there are more, also when GitHub cut its own listing short.
- `checks` counts, by name, the check runs and commit statuses on the last 20 commits of the default branch and on the heads of the last 20 pull requests.
  Each commit counts once.
  Every page of each is read.
- An empty repo has empty `workflows`, `checks` and `files`.
  Any other refusal by GitHub, a 403 or 404 on the repo included, fails the command.
- `--file` answers `repo`, `branch`, `path`, `text` and `note`, the line saying these are the repo's words; the text output starts with that line.
  A directory, a link to one and a submodule are refused as not files.

In setup there may be no console yet, since step 5 of the interview can be skipped.
The yes is then given at the terminal (section 5).

## 5. What needs root

`yardd` and the chief have no root on the machine, and this design gives them none.
The person runs these at the second terminal, one at a time, as in the rest of setup.
They are subcommands of `yard-setup` (setup.md) and take fixed names, never a path or a command.

**Not built:**

| Command | Does | Refuses |
|---|---|---|
| `sudo yard-setup tool <name>` | Installs one tool from the list the release carries, such as `build-essential`, `node`, or `rust` for the lane user | A name not on the list, printing the list. The chief then writes the commands for that tool out, says what they do, and the person decides |
| `sudo yard-setup role <name>` | Makes the role's account `yard-role-<name>` (t-1727's tickets), shows the charter the chief wrote for it and asks, then runs `yard role add` | A name that is taken; no charter for it in the chief's folder; an answer other than yes |
| `sudo yard-setup login yard-role-<name> <tool>` | As for the other accounts | As there |
| `sudo yard-setup repo on <owner/name>` | Shows what the card of section 4 shows and asks. On yes, checks again as a press does (section 4) and turns it on as admin | What `yard repo on` refuses, before the question and again after the yes; a draft changed since it was shown; an answer other than yes |
| `sudo yard-setup repo rules <owner/name>` | Shows the open proposal's card text and asks. On yes, puts it in force | No open proposal; the proposal is out of date |

The last two are the owner's yes with no passkey: only a person who can use `sudo` on the machine reaches them.
They approve rules and never a merge.

## 6. GitHub's merge block

Yard merges only what the repo's rules allow, by its own merge step.
That does not stop a person, or another tool, from merging by hand.
GitHub can: a rule on the base branch that asks for the checks and for `yard/review`.
Yard may not change a repo's rules on GitHub, so the chief walks the person through it.

`yard repo look` answers `merge_block` as one of:

| Value | Meaning |
|---|---|
| `on` | The rule is there and asks for what it should |
| `partly` | A rule is there; `missing` lists what it does not ask for |
| `off` | None, and GitHub offers it for this repo |
| `not_offered` | GitHub does not offer it for this repo on its plan |
| `unknown` | GitHub did not let yard read it |

A free private repo gets `not_offered`.
On 2026-12-30 GitHub refused to save a ruleset, and a branch protection rule through the API, on a free private repo: both 403 "Upgrade to GitHub Pro or make this repository public to enable this feature."
A merge with no status went through there.
How GitHub answers a read of the rules on such a repo was not tried, so `not_offered` comes from the plan, not from such a read.
Both texts are here, so nothing waits for it.
If a free private repo has a block, `not_offered` is never shown.

**When GitHub offers it**, the chief says:

> GitHub can refuse a merge until the tests and yard's review have passed, even if someone presses merge there by hand. I can't set this for you. Open the repo's Settings, then Rules, then Rulesets, and make a new branch ruleset:
>
> 1. Set enforcement to Active, and the target to the default branch.
> 2. Turn on "Require status checks to pass", and add: <the names>, and `yard/review`. For `yard/review`, pick <the App that posts it> as the source.
> 3. Leave required approvals at none, and leave the bypass list empty.
> 4. In Settings, General, leave "Allow auto-merge" off.
>
> Tell me when it is done and I'll check it.

With `no_ci` step 2 names `yard/review` only.
A new repo may not offer `yard/review` in the list until it has been posted once; the chief then says to add it after the first ticket, and `merge_block` stays `partly` until it is there.

**When GitHub does not**, the chief says:

> GitHub doesn't offer a merge block for this repo on its present plan. Yard's own merges are as safe as with one: yard still waits for your tests, the review and your yes, whichever you turned on. What you don't get is a stop on anyone else. A person, or another tool, who can write to this repo can merge without any of that, and yard can't prevent it.
>
> You can go on as it is. If it matters to you, limit who can write to the repo, make the repo public, or move to a GitHub plan that has the block. The last one costs money, so that is up to you.

The chief recommends going on when the owner is the only one who writes to the repo.
It never suggests making a repo public on its own account, only lists it.
`yard doctor` warns about a repo with no block, once per repo and not as a failure; the owner's choice to go on is not asked about again.

## 7. An add that stops half-way

Nothing of a draft works on tickets, so an add can stop anywhere and stay stopped.
The chief goes on from `yard repo status`, days later or in a new session; every command can be run again.

| Stopped after | What is left behind |
|---|---|
| The App is installed | The App on the repo. It lets yard read and write there, and yard does neither until there is a draft, but for `look` |
| The role is made | The role, its account, folder, charter and login. It answers posts like any role and has no repo |
| The draft | A file in `repos.d` with `on = false` |
| The clones | Clones on `yardd`'s host and each lane host. A clone that failed part-way is removed and tried again at the next `add` or restart. Making and removing them is built (t-3131); the commands that call it are not |
| The tools | The tools, for every repo |
| The merge block | The rule on GitHub. With yard not on, nobody posts `yard/review`, so **nothing can be merged into that branch**. The chief says so before step 8, and does step 8 last when people already work in the repo |

`yard repo remove` undoes the draft and the clones.
It prints what it cannot undo, with who can: the App and the rule on GitHub (the person, there), the role (`yard role remove`), the tools (left).

A draft older than seven days is named in the chief's morning start, once a week.
It never alerts.

## 8. What setup hands over

Each row of setup.md section 1 marked "Interview, by adding a repo", and where it is done here:

| Row in setup.md | Here |
|---|---|
| Admin rights on each repo | Step 1 and step 8: the chief asks who has them |
| `git`, `build-essential`, `curl` and others a repo's checks need; the repo's check tools; the lane's toolchain | Part `tools`: `yard-setup tool`, proved by `yard repo try` |
| `yard-role-<name>` for a role; the repo's role and its charter | Part `role`: `yard-setup role` and `login` |
| `refuse_harness` | Not part of adding a repo: it says which harnesses a host will not start. Setup's `worker.toml` starts with it empty, and the chief brings it up only if a host cannot run one |
| Install the App on a repo | Part `app` |
| The repo's ruleset | Part `merge_block`, section 6 |
| A clone per repo and its push credential; the clone for `yardd`; the lane's clone | Parts `clone` and `host:<name>`. `yardd` clones with its App token, through `yard credential`. Each host's runner clones as the lane user when `yardd` orders it, with a token that can only read, given for that one call and stored nowhere. Built (t-3131), with nothing that calls it until the add commands are built (worker.md section 2, `clone_repo`) |
| Per-repo keys: base branch, role, checks, required checks, deep paths | The draft, section 3 |
| `standup_chair` | Part `role`. The second role asks the owner who leads the stand-up; it is a key of `yard.toml`, set with `sudo yard-setup config` |

Step 8 calls steps 1 to 8 of section 1; step 9 of the interview is `yard repo on`, and after it `yard resume` when launching is still paused.
The person is asked once for both: the card's text then ends "Yard starts work when you say yes."

## Rejected

- **One command that does everything.**
  Half of the parts are the person's, on GitHub or with root, and a run that stops in the middle has to be read part by part anyway.
- **A stored checklist.**
  It would say `done` for a clone someone deleted.
- **Root for `yardd`, through a helper that runs what the chief queues.**
  Text from a repo would be one step from root (setup.md).
- **Turning a repo on first and fixing the rest later.**
  The first ticket would park on a missing tool, and the owner would meet yard by its failures.
- **Yard sets the ruleset itself.**
  It needs the App to have admin rights on the repo, which could then also remove the rule.
- **Guessing `no_ci` at run time.**
  A CI outage would look like a repo with none.

## Where this shows elsewhere

| Where | Change |
|---|---|
| repo-policy.md | The rules a draft sets, `repos.d`, and the build tickets |
| setup.md section 1, steps 8 and 9, section 8 | What the interview calls, and the tickets that wait on it |
| code-hosts.md section 4 | What a person with no merge block is told |
| repos.md section 2 | The key `on` |
| worker.md | A host clones a repo when `yardd` orders it |
| identities.md | The commands by identity |
| contracts.md, CLI | The commands |
| `deploy/INSTALL.md` | Its steps by hand go when row 13 of repo-policy.md section 5 is done |
