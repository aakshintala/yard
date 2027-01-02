## 5. The two GitHub App keys and optional outside key

The owner's optional personal access token is named by `[github.outside] key_credential = "outside.token"`.
The unit loads `outside.token` from the same protected credentials directory with `LoadCredential=`, and `SetCredential=outside.token:not-connected` supplies the missing-file default.
Only yardd reads it; absence, the sentinel or an unreadable file never prevents startup.
`yard doctor` reports loaded or not loaded without failing for absence.
Remove the file and restart to disconnect it.
It is never an argument, process environment credential, log, error or `github_calls` value.
The separate outside HTTP client has no redirects or retry layer, and permits only the two writes above; it never exposes the key through `gh-token`.
The two App keys retain their required-key startup rules below.

On a Linux host, the activations of a role with no account set are trusted owner-side sessions sharing yardd's uid and admin access to the store, including with a service-host worker token.
They need the owner's harness login; a role whose `account` is set has its own user and login instead (section 3, A Unix user per role).
On a Mac home each role has its own from the first start.
The review-trust and enforcement guards continue to cover in-process lane jobs, not these role sessions.

- On yardd's host (Linux) both PEM files sit in a root-owned directory, mode 0400.
  The `yardd` unit loads them with systemd's `LoadCredential=agents.pem:<path>` and `LoadCredential=reviewer.pem:<path>`.
  systemd copies them to a directory only the running service can read.
  A shell as `yard` cannot read the source files.
  The unit also has `SetCredential=agents.pem:not-connected` and `SetCredential=reviewer.pem:not-connected`, which systemd uses only when that file is not there, so it starts with the folder empty.
  A configured `key_credential` that reads `not-connected` is a missing key, and `yardd` exits at start naming it.
- On a Mac home, decided and not built, launchd has no `LoadCredential=`.
  Both files sit in `/etc/yard/credentials`, which only `yard` can open (folder 0700, files 0400, owner `yard`), and the `dev.yard.yardd` plist sets `CREDENTIALS_DIRECTORY` to it.
  A shell as `yard` can read them there, so nothing but `yardd` runs as `yard` (section 3, yardd's host (a Mac), Keys).
  The rest of this section holds for both.
- Config: `[github.agents] key_credential = "agents.pem"` (and the same for `reviewer`), read from `$CREDENTIALS_DIRECTORY`.
  yardd's host uses it in place of `key_path`; `key_path` stays for tests and the scratch setup.
  Each App has exactly one of `key_path` and `key_credential`, or the config fails to load.
  `deploy/systemd/yardd.service` has `User=yard`, both `LoadCredential=` lines and both `SetCredential=` lines.
  With no repo, `[github]` may be left out and no key is loaded (setup.md section 8).
- `yardd` keeps the key in memory only while signing a JWT.
- Agents App tokens reach the conductor and lanes through `yard gh-token --repo owner/name`, which returns an installation token limited to that repo and to the caller's permission set.
  GitHub's tokens last 1 hour.
  `yardd` gives the same token again to the same caller for the same repo and the same permissions until it is 50 minutes old, so one it hands out has at least 10 minutes left; another caller, repo or permission set gets its own.
  A restart of `yardd` starts afresh.
  The sets:
  - conductor (worker): `contents`, `pull_requests`, `issues` and `actions` write; `checks` and `statuses` read.
  - role: the conductor's set, for a configured repo naming it as `role`, import `triage` or `second_review.role`; the role with `chief = true` gets every configured repo.
    Other configured repos are available only with `--read-only`, which grants `contents` read and no write permission; unconfigured repos are refused.
    The set carries no `workflows` unless explicitly requested by a grant holder.
  - lane: `contents` read, for its ticket's repo.
    A job fetches; it does not push, open a PR or comment.
    The conductor does every GitHub write (contracts.md), so repo code running in a job holds nothing that can write to GitHub.
  - review worker: `contents` read, for the repo of a ticket `yardd` sent it.
  - no token `gh-token` gives carries `administration`, `checks` or `statuses` write, and the code behind it refuses to ask for them; only a grant holder's explicit `workflows` request adds `workflows` write.
  - admin: any configured repo, the conductor's permission set, never `workflows`.
- `yard gh-token` prints the bare token; with `--json` it prints `{token, expires_at}`.
  The socket and HTTP command answers that JSON.
  `expires_at` is the ISO 8601 UTC string GitHub gives.
  Each request for a new token to GitHub goes to `github_calls` with the actor.
- `worker:review` gets `gh-token` only once review trust is on, only for the repo of a review, behaviour review or verify job `yardd` launched on it, and only after the review worker's receipt for that job is recorded (Review trust comes from the worker's receipt, below).
  A job that is reserved but not sent, or that ran in a lane before `trust-on`, gets no token.
- The config load does not read a `key_credential`.
  `yardd` reads it at startup and refuses to start when `$CREDENTIALS_DIRECTORY` is unset or the file is missing.
  `yard doctor` asks `yardd` which keys it loaded; with `yardd` down it says it cannot check and that systemd loads the key (on a Mac home, that `yardd` reads it from its keys' folder).
- A `key_credential` file systemd gives a `User=` service is root-owned with its access in an ACL, which `stat` shows as 0440.
  So a key file directly inside `$CREDENTIALS_DIRECTORY` that root owns, with no access for others and no write for group, is read in any mode; every other key file needs no group or other bits (t-1422, `push::apns::mode_allows`).
  The Yard app's push key (`[console] apns_key_file`, app.md Notifications) follows the same rule.
  `yardd` gives why it refuses that key in its status (`push`, with `off` and `key_refused`).
  It tries the key at each ask, from the config in force, as each send does, so a chmod or a config reload shows without a restart; and it tries the key even while another `apns_*` setting is unset.
  `yard doctor` asks it: a refused key fails with that reason; a loaded one passes; with `yardd` down, or an older `yardd` that does not answer, it passes and says it cannot check.
  Unset, push is off and the check passes.
  The answer never carries the key or its contents (D-1422-1).
- A role activation's git uses its activation token and the network API, with its own git config and a helper without `--socket`; it never falls back to the socket's admin identity.
  yardd's git and lane, review and worker jobs retain their existing helpers.
- `yard credential` is a git credential helper that calls `gh-token` for the remote's repo, so a long lane never holds a stale token: what it gets has at least 10 minutes left.
  For a role not named for a configured repo, it retries with `--read-only`; a named role keeps its existing write permissions.
  `yard find` can use a read-only token to copy and refresh a private configured repo when its public copy is unavailable.
  It reaches `yardd` by what its environment and config give it: the network API when `YARD_URL` or `[client] url` is set (section 2, The network API), the socket otherwise.
  It speaks git's credential helper protocol for `get` only; `store` and `erase` do nothing.
  The token it presents decides what it gets back: the lane's token gets `contents` read, the worker's own token gets the conductor's set.
  Git sends a helper no URL path by default, so the worker sets `credential.https://github.com.helper = !yard credential` and `credential.https://github.com.useHttpPath = true` in each worktree, a reused one included.
  Until the network API is in place, a local job reaches `yardd` only by the socket and a check's environment is clean, so the launch puts the config on the command line, and names the `yard` binary it is running by absolute path, since a check's `PATH` need not hold yard's directory: `!'<yard>' --config '<yard.toml>' credential`.
  An empty `helper =` comes first, on purpose: it drops any helper configured earlier, so a stale one cannot hand a lane a long-lived token.
  The helper answers only `protocol=https`, `host=github.com` and a `path` of `<owner>/<name>` or `<owner>/<name>.git` naming a configured repo; for anything else it prints nothing, so git falls through and gets no token.
  `gh` gets `GH_TOKEN="$(yard gh-token --repo owner/name)"`.
- No git process that holds a token that can write runs in a repository a job could have written.
  A job can plant a hook, a filter, an `fsmonitor` command, a `credential.helper` or a rewritten remote URL in its worktree's git config, and git would run it with whatever is in the environment.
  A worktree shares its clone's git directory, so what a job plants there is the clone's config and hooks too: the clone a lane's worktree hangs off counts as written by the job.
  So every git command in a lane's worktree or in that clone, the conductor's included, runs with the lane's token and no other; that token reads and cannot push.
  Every write to GitHub through git, the push of a commit and the deletion of a branch, is made from a bare repository per repo that the worker owns and no job's user can write: the commit to push crosses from the worktree as a bundle file (`git bundle create`, run in the worktree with no write token), the worker fetches it from the bundle into its own repository, and pushes by refspec from there with its own token.
  A bundle is data: fetching from one runs nothing of the lane's.
  A bundle that holds a ref other than the expected commit is refused.
  For a push, the worker checks the commit's object format against its bare repository.
  If they differ, it fetches the remote into a new bare repository in that format before switching, and leaves the previous repository on disk for recovery.
  It refuses the switch if the previous repository has refs or linked worktrees, so a format repair cannot hide locally held work.
  This binds from migration step 5; before it, jobs and `yardd` share a user and a job can already read the store.
  Turning off hooks and `fsmonitor` with `-c` on each command is not enough, since the list of settings that run a program is long and grows with git.
- The reviewer key never leaves `yardd` and has no command.
  `yardd` posts `yard/review` on a commit when the store shows the reviews on that ticket recorded on that exact head with no open finding, counting only `review.done` and `verify.done` records whose actor is `worker:review` and whose job has a receipt for that head (below).
  The actor is resolved from the review worker's token, which only `yard-review` holds; no job, lane or lane-host worker can read it (section 3).
  This rule and the review worker land together, and the rule turns on only through `yard review trust-on` (migration step 7); until then `yard/review` is posted from every review record, as section 7 says.
- The reviewer key also posts `yard/ci` on a PR's head, for a repo that sets `ci_verdict`: `yardd`'s verdict on that head's CI (ci-throughput.md section 1).
  It is a commit status like `yard/review`, so the App's `statuses` permission covers it and nothing widens.
  It is never posted on main.
- Every token made at GitHub goes to `github_calls` with the actor.
  Each `gh-token` request, a reused token's included, also writes one row of its own, with method `gh-token`, the repo as its route, the actor and an `outcome` of `granted`, `refused`, `unconfigured` or `github_error`, so a refused request leaves a record too.
- A Mac that is a lane host only holds neither key once its worker uses `gh-token`.

The `workflows` permission: roles, not lanes.
- A `gh-token` carries `workflows` only for a role whose config grants it (`may = ["workflows"]`, section 1), and only when asked for: `yard gh-token --repo <r> --workflows`.
  A grant holder gets the conductor's set plus `workflows`; anyone else sending the flag is refused; without the flag nobody gets `workflows`.
  Conductor and lane tokens never carry it.
- `yard gh-token --repo <r> --read-only` gives `contents` read only, and is refused with `--workflows`.
  A role may ask for any configured repo, even one that does not name it; other actors remain limited to their existing repos.
  A lane host's worker asks it for the token its runner fetches a tools commit with (worker.md section 9), so a token with the conductor's set never reaches where jobs run.
- A ticket whose push changes a workflow parks at push with the new reason `workflow_edit`, for the roles holding the grant.
  One of them pushes the branch with its own token and unparks; the change then goes through the PR, CI and review like any other.
- What counts as a workflow change: a path under `.github/workflows/` whose content at the head to be pushed differs from both its content at the remote branch's head and its content at the newest commit of the base branch that is an ancestor of the head to be pushed.
  Blobs are compared, not commit lists.
  That leaves out what is already pushed and what came in with a merge of the base branch, and still catches a merge commit whose resolution changes a workflow, because that content matches neither side.
  A path absent on one side differs from a path present.
  One case passes the compare and may still fail at GitHub: a branch that puts a workflow it changed earlier back to the base branch's content.
  The content is the base branch's, `permissions:` included, so nothing is asked, of a role or of the owner: the branch ends with the workflow the base branch already runs, which grants nothing the repo does not grant today; if GitHub refuses the conductor's push for want of `workflows`, the ticket parks `workflow_edit` all the same.
  A second case: GitHub compares a branch it is asked to create with main's tip, not the merge-base, so a first push of a branch that is behind main on a workflow it never touched is refused too.
  The push step merges main into it first; a conflict starts the merge repair, and the park comes only when GitHub still refuses once main is in the branch (parks.md section 3b, DECISION-t-1456-1, which replaces the held push on a conflict from DECISION-t-1170-1).
- On a host where a grant holder's session runs as `yardd`'s own user, the socket reads that session as `admin`, which never gets `workflows`, so `yard gh-token --workflows` cannot serve it.
  There the grant holder pushes by hand:
  - It gets the held commit into its own clone: by fetching, or, when the commit is only on the lane's host, with `yard park bundle` (parks.md section 3b).
    It reads the workflow change there before pushing.
    The grant holder never fetches from the lane's worktree instead, since git there runs under the lane's config and hooks.
    A held push's `seen` names `yard park bundle`, as a held close's does, so the park can be carried out wherever the lane ran, a remote host included (t-822).
  - It pushes exactly the park's commit, by its sha, to the ref the park names: for a held push the ticket's branch, `git push <remote> <sha>:refs/heads/<branch>`; for a held close `refs/yard/closed/<ticket>`, as parks.md section 3b gives.
    It pushes from its own clone, never from the lane's worktree, whose hooks and config the lane controls.
    It uses its own GitHub credential, never forces, and never pushes to the base branch.
  - It then runs `yard unpark --why <text>`, saying it pushed by hand.
    `github_calls` has no row for a push made outside `gh-token`, so the unpark is the record: `yardd` puts the sha it read on the remote (below; for a held close, the head of `refs/yard/closed/<ticket>`, when it is the commit the close held) on the `unparked` event as `pushed`, with the text as `why`, and Activity's unpark entry shows both (console-api.md, Activity).
    No board post records it, since a park opens no thread (t-697).
    The unpark rule below does not care who pushed.
  - The rule below applies to a push to the branch: when an owner question is needed, no push before the owner's approving answer.
    A held close asks the owner nothing (parks.md section 3b).
  - This lasts until roles run as users of their own (the lane-user work).
    After that, `gh-token --workflows` is the only route.
  - Getting the bundle on such a host: the grant holder's session reaches the socket as `admin`, so `admin` may run `yard park bundle` on any `workflow_edit` park, whatever its taker.
    `park.bundled` records `admin` as the actor and the park's taker beside it.
    There is no `--as` flag: a name typed by a session that shares the uid proves nothing.
    Bundling is read access only; the push is unchanged.
    This ends per role, with the hand route: once a role has a live token bound to a uid other than `yardd`'s (`yard token issue --bind-uid`), its socket sessions resolve to its role identity, and `yardd` refuses `admin` that role's parks again; `admin` still gets a park the owner takes (the owner over SSH).
    A role with no such token still shares the uid.
    There is no config switch for this.
  - A role token does not outrank the uid rule on the socket: while every session on the host is the same user, any of them can present any role's token, so the token proves nothing.
    `admin` gets no `workflows` on such a host, since that would give it to every session there.
- Two cases have their own rules in parks.md section 3b: a ruling that sends the workflow change back to the lane when nothing was pushed, and closing a ticket whose saved work changes a workflow.
- On unpark, `yardd` reads the remote branch's head with its own token.
  If it equals the head recorded on the park, `yardd` records `Pushed` and goes on.
  It takes no sha from the caller and adds no flag.
  If they differ the park stays, and the refusal names both shas; a remote head that is neither the held head nor the one `push.held` recorded at the park (`remote`) is refused naming all three.
  A `yard unpark --ruling` with the remote branch where it was at the park sends the change back to a fix job instead (parks.md section 3b).
- The commit to push may be on the lane's host only.
  `yard park bundle <ticket> --out <file>`, for the park's taker, writes it as a bundle with one ref, written in the worktree as the push step writes one for the worker, and prints the commit and the ref to push it to.
  The taker fetches the bundle into its own clone and pushes from there.
- A held push always parks `workflow_edit` for the grant holder, who reads and pushes every workflow change.
  The owner is asked before pushing when a job gains an effective write scope, `write-all`, or `id-token`; a job uses the repository default because neither it nor the workflow sets permissions; a job or step newly uses a secret other than `GITHUB_TOKEN`, `secrets: inherit`, or an environment; or the workflow newly uses `pull_request_target` or `workflow_run`.
  A file Yard cannot parse or assess also asks.
  A new job inherits the workflow's permissions; a new job inheriting write asks, one inheriting only reads does not.
  Read scopes added, removed or narrowed scopes, and a new read-only file do not ask.
  The comparison is against the remote branch's file, or the base file when the remote has none.
  A deleted file asks nothing.
- When a question is needed, the grant holder does not push before the owner's approving answer, and unpark waits for it; a role decision never substitutes.
  When none is needed, the park says reads only and unpark waits for no owner answer.
  A new held head withdraws earlier unanswered questions; an approval applies only to its own question.
- Conductor and lane tokens never carry `workflows` because the conductor acts on a lane's diff without judgement, so a lane could then rewrite the required check.
- The agents App's installation must hold `workflows` write for this; granting it is the owner's step.

### One App in place of two (built in part)

**One App can hold the guarantee, with one loss, once review trust is on.**
The guarantee: nobody but yard can make a review count as passed.
With two Apps, GitHub's rule tells the agents App from the reviewer App.
With one App the rule cannot, so the split moves to the tokens: `yardd` alone holds the App's key, and no token it hands out can write a commit status or a check result.
GitHub enforces what a token may do.
What is lost is a second barrier ("What is lost", below).
An install with two Apps keeps working and need not move.

Built: the tokens ("How the tokens are kept apart", below, except `yard doctor`'s check of the grant), for two Apps too; and setup turning review trust on (ticket 4).
Not built: the config, the setup of one App and the move that make one App a supported choice.
Until ticket 3 below lands, make two Apps.
Today's config accepts the same App in both tables, but nothing yet refuses it while review trust is off.

#### Review trust comes first

**The guarantee holds only while review trust is on, with one App or two.**
Before `yard review trust-on`, `yardd` posts `yard/review` from every review record, and a lane can tamper with those (section 7).
It then posts the false pass itself, so neither GitHub's rule nor a cut-down token stops it.
Two Apps do not close this gap.

So one App needs review trust, and what trust needs: `enforce = "on"`, jobs run by a worker and not by `yardd`, and the review worker and its runner under their own accounts (section 6, steps 5 to 7).

- `yardd` refuses to start, or to load a config, with one App and any repo configured while review trust is off.
  The error names `yard review trust-on`.
  With no repo it starts, so trust can be turned on first.
  `yard doctor` reports the same.
- Setup turns trust on before the first repo (ticket 4).
  Setup makes one App only once that is built.
- An install with two Apps and trust off keeps running as today.
  It does not have the guarantee until it turns trust on, and it cannot move to one App before that.

#### What GitHub's rule can still tell apart

A required check in a branch rule may name the App it must come from.
That is an App and not a token: the API field is one `integration_id` (GitHub docs, "REST API endpoints for rules"), and "if the status is set by any other person or integration, merging won't be allowed" ("Available rules for rulesets").

| Who sets `yard/review` | Two Apps | One App |
|---|---|---|
| A person, or another App | Does not count | Does not count |
| A workflow's `GITHUB_TOKEN`, which belongs to an App of GitHub's own ("GITHUB_TOKEN") | Does not count | Does not count |
| An agent's token | Refused, and would not count | Refused, but **would count** if GitHub took it |
| `yardd`'s token for posting | Counts | Counts |

So the rule stays, and its source is still set.
It no longer guards against yard's own tokens.

#### How the tokens are kept apart

An installation token can be made with fewer permissions than the App holds, and for one repo.
Made with no `permissions`, it gets everything the App has.
GitHub's answer lists the permissions the token got ("Generating an installation access token for a GitHub App").

| Rule | Why |
|---|---|
| Every token is asked for with its permissions written out | Asked for with none, a token carries the installation's whole grant, and with one App that includes writing statuses |
| `yardd` keeps two tokens per repo. The working one has the conductor's set, plus `workflows` write when the installation holds it, which merging a PR that changes a workflow needs. The posting one has `statuses` write and nothing else, and is used only to post `yard/review` and `yard/ci` | A leaked working token cannot post a result |
| For its working token `yardd` reads the installation's grant first and asks for no more than that. It reads the grant again each time it makes one, so a changed grant counts from the next token, within 50 minutes. If the grant has nothing yard needs, no token is asked for | GitHub does not give a permission the App lacks, so an install that granted less would otherwise stop working |
| `yardd` compares the permissions in GitHub's answer with those it asked for. If the answer has no list, or anything more than was asked (`metadata` read aside), the token is dropped, the request fails, and the outcome is recorded: `wrong_permissions` on the token request's row in `github_calls` | A mistake is caught before the token is used |
| The code behind `yard gh-token` refuses to ask for `statuses`, `checks` or `administration` write, whoever the caller is | One place to read, and one test |
| The posting token has no command and is never handed out, printed or logged. It is masked in outbound text like the others | As the reviewer key today |
| The App is never given `checks` write or `administration`. `yard doctor` fails when the installation has either (not built: ticket 3) | No token can then have them |

These rules apply to an install with two Apps as well.

#### Every way round it

"Role" means a role, the chief included, or a lane-host worker: those whose tokens can write.
A lane's or review worker's token only reads contents, so GitHub refuses it every write below.
Which permission each call needs is from "Permissions required for GitHub Apps".

| An agent tries to | Two Apps, today | One App |
|---|---|---|
| Post `yard/review` or `yard/ci` as a commit status | Needs `statuses` write. No agent's token has it, nor does the agents App, and the rule names the other App | Its token lacks `statuses` write. That is the only barrier, and GitHub refused a cut-down token's post on 2026-12-30 (test 1 below) |
| Create or change a check run named `yard/review` | Needs `checks` write, which neither App has | The same. If a check and a status share a name, both must pass ("Troubleshooting required status checks"), so a false check could not replace the status |
| Change a workflow so that its `GITHUB_TOKEN` posts the status | Pushing the file needs `workflows` write, which only a grant holder gets, and the owner is asked when a job gains write scope. The status comes from GitHub's own App, so the rule rejects it | The same |
| Run or rerun a workflow (`actions` write) | It runs with `GITHUB_TOKEN`: as above | The same |
| Make CI report a false pass that `yardd` then repeats as `yard/ci` | Reading and review of workflow changes, above. `yard/review` is separate and still needed | The same |
| Change the branch rule, its named App or its bypass list, or the default rights of `GITHUB_TOKEN` | Needs `administration` write, which neither App has | The same |
| Use a bypass | Neither App is on the rule's bypass list (`deploy/INSTALL.md` section 5) | The same. The one App must never be on it, since every role's token would then pass |
| Merge through GitHub, or push to the base branch, with no passed review | A role's `contents` write is enough for the call; the branch rule refuses it. In a repo with no such rule nothing on GitHub does (repo-add.md section 6) | The same |
| Leave the merge to GitHub's auto-merge | Off on every repo `yardd` gates | The same |
| Reuse a pass on other code | A status belongs to one commit. `yardd` posts on the exact head reviewed and merges with that head's sha | The same |
| Ask `yardd` for a wider token | `gh-token` gives fixed sets. The only wider one is `workflows`, for a grant holder, and it refuses the three writes above for everyone | The same |
| Ask GitHub for a wider token | Making one needs a JWT signed with the App's key ("REST API endpoints for GitHub Apps"). A token cannot make another | The same |
| Take the App's key | Only root and the running `yardd` can read it (above). The agents key alone cannot post a result | The same protection, but the one key can post a result |
| Take a token from `yardd`'s memory or from text it sends | Tokens are masked in outbound text. The working token cannot post | The same, because of the two tokens above |
| Get a user token, by having a person authorize the App | It has what both the App and the person may do ("Generating a user access token for a GitHub App"). The reviewer App could give one that writes statuses | Treated as if its status would count. Making one needs the App's client secret or its device flow, so yard keeps no client secret and the device flow stays off |
| Write a false review record, so that `yardd` posts the pass itself | The receipt rules below, **once review trust is on**. Before that nothing stops it | The receipt rules. `yardd` does not run one App with a repo while trust is off |

#### What is lost

- **A second barrier.**
  Today, if yard handed an agent too wide a token, GitHub would still refuse the status: the agents App does not have that permission.
  With one App, such a bug would let an agent pass its own work.
  The checks above exist for this, but they are yard's own code.
- **A separate key.**
  Today the agents key alone cannot post a result.
  Both keys sit in one folder, so someone who reads that folder has both already.
  The difference is a key that leaks alone, from a download folder for example.
- **A separate rate limit.**
  Posting shares the working calls' allowance.
  It is one small call per result.

An owner who wants the second barrier keeps two Apps.
Setup makes one.

#### Who may be given what

The App itself holds: `contents`, `pull_requests`, `issues`, `actions` and `statuses` write; `checks` and `metadata` read; and `workflows` write only when a role holds that grant.

| Holder | Repos | `contents` | `pull_requests`, `issues`, `actions` | `checks` | `statuses` | `workflows` |
|---|---|---|---|---|---|---|
| Lane | Its ticket's | read | none | none | none | none |
| Review worker | A review job's, once it has a receipt | read | none | none | none | none |
| Lane-host worker (the conductor's set) | Configured repos | write | write | read | read | none |
| Role | Configured repos that name it as `role`, import `triage` or `second_review.role` | write | write | read | read | none |
| The chief | Every configured repo | write | write | read | read | none |
| Role or chief with the `workflows` grant, asking with `--workflows` | As its row above | write | write | read | read | write |
| Admin | Every configured repo | write | write | read | read | none |
| Role or chief, asking with `--read-only` | Every configured repo | read | none | none | none | none |
| Any other holder above, asking with `--read-only` | As its row above | read | none | none | none | none |
| `yardd`, working token | One each | write | write | read | read | write, if the installation has it |
| `yardd`, posting token | One each | none | none | none | **write** | none |

GitHub adds `metadata` read to an App.
Nobody gets `checks` write or `administration`.
Apart from `yardd`'s two rows, this is what `gh-token` gives today.

#### Config

- One App: `[github.agents]` names it, and `[github.reviewer]` is left out.
  The key file keeps the name `agents.pem`.
  The unit needs no change: a missing `reviewer.pem` matters only when the config names it.
- Two Apps: both tables, as today, with the same meaning.
- Both tables with the same `app_id` also mean one App.
  An older `yardd` needs both tables, so this is the form to use before going back to an older release.
- With one App, `yard status`, `yard doctor` and `github_calls` name it `agents`.
  The route shows which calls posted a result.
- `[github] earlier_logins`, empty by default, lists logins yard's App had before a move.
  Yard finds its own earlier issues by their author (`sync.rs`), and a move changes that author.

#### Moving from two Apps to one, and back

**Keep the reviewer App and widen it.**
The branch rules already name it and its posted statuses still count, so no rule changes and no review is repeated.
Widening the agents App instead would mean changing every repo's rule, and every open head's pass would stop counting.

To move:

1. Run a `yardd` that has tickets 2 and 3, with review trust on (`deploy/INSTALL.md` section 12).
2. On the reviewer App's page, add the permissions listed above.
   Accept them on each installation: until then it keeps its old ones ("Approving updated permissions for a GitHub App").
   Check that it is installed on every repo and that its device flow is off.
3. In the config, put the reviewer App's `app_id` and `key_credential = "reviewer.pem"` under `[github.agents]`, and remove `[github.reviewer]`.
   Add the old agents App's login to `earlier_logins`, and the kept App's login to each repo's `team_logins`.
4. Restart `yardd`.
   A reload is not enough: tokens of the old App can stay cached for 50 minutes.
5. Run `yard doctor`.
   See one ticket open its PR, get `yard/review` and merge.
6. After an hour, when the last token of the old App has expired, uninstall the old App and delete its key.

To go back:

1. Install the agents App again if it was removed, with a new key if the old one was deleted.
2. Restore both tables, and put the kept App's login in `earlier_logins`.
   Restart `yardd` and run `yard doctor`.
3. After an hour, take every permission but `statuses` write off the reviewer App.
   A removal takes effect at once ("Modifying a GitHub App registration").

Review trust stays on when going back.

An install that began with one App goes to two by making a new agents App and following steps 2 and 3.
The App it has becomes the reviewer, so its rules stay as they are.

#### GitHub's one-click form

**One App can be made this way.**
GitHub calls it a manifest: a web form sends the App's settings, permissions included, and the person only names the App and presses a button ("Registering a GitHub App from a manifest").
Each run makes one App, so with two Apps it would be done twice.
GitHub's form made the App from a local file on 2026-12-30 (test 5 below).

- `yard-setup` writes a small page with the form.
  It asks for the permissions above, `public: false`, and no webhook.
- GitHub then sends the browser to the form's `redirect_url` with a code in the address.
  Within an hour that code can be exchanged, once, for the App's ID and private key.
  The code is as secret as the key, so it goes to `yard-setup`'s hidden prompt and never to the chat.
- `yard-setup` makes the exchange (`POST /app-manifests/{code}/conversions`), stores the key and shows the ID.
  The answer also holds a client secret and a webhook secret; it drops both unread.
- The person still installs the App on their repos and sets the branch rule.

If the redirect does not work on a machine with no web server (test 5), setup keeps the steps by hand.

#### What GitHub answered (2026-12-30)

The owner ran the tests on 2026-12-30, in a free organization with one private repo and one public repo, and one App made from the form with the permissions above.
Test 3 ran in the public repo, because a free plan has no branch rules on a private repo (the last row).
The App's ruleset names the App as the source of `yard/review`.

| # | Claim | What GitHub answered |
|---|---|---|
| 1 | A cut-down token cannot post a result | In both repos, with the conductor's set: a commit status POST 403 and a check run POST 403, both "Resource not accessible by integration"; asking for `statuses` write through `access_tokens` 401, "A JSON web token could not be decoded". No status or check was left on the commit |
| 2 | The answer lists exactly what was asked | The answer equalled the set asked for, `metadata` read aside, for the lane, working, working with `workflows`, and posting sets |
| 3 | Only the App's status meets the rule (public repo) | With the working set, a merge through the API: with no status, 405 "Required status check "yard/review" is expected."; with that status set by a person, 405 "was not set by the expected GitHub app."; with it set by the posting token, 200, merged |
| 4 | A push that changes `.github/workflows/` is refused without `workflows` | The working set's ordinary push was accepted, and its push of a workflow file refused ("refusing to allow a GitHub App to create or update workflow ... without `workflows` permission"). With `workflows` write added it was accepted |
| 5 | The form works with no web server | The form, sent from a local file with `redirect_url` on `127.0.0.1` where nothing listened, made the App; the code read from the address bar was exchanged; the key signed `GET /app`; the permissions were those asked for |
| Free plan, private repo | Whether a free private repo has a block | Saving a ruleset and saving a branch protection rule through the API: both 403 "Upgrade to GitHub Pro or make this repository public to enable this feature." A merge with no status went through. The rules page said only "You haven't created any rulesets", with no word about the plan |

Not tried: whether the two installed Apps' permissions match the lists above.

#### The build

Paths are under `yard/`.
Each ticket also changes this section and removes "not built" from what it builds.

| # | Ticket | Files | Needs |
|---|---|---|---|
| 1 | Done 2026-12-30: tests 1 to 5 and the free-plan check ran; the answers are under "What GitHub answered" | `docs/design/identities.md` | |
| 2 | Done 2026-12-30. Tokens kept apart: written-out permissions, the working and posting tokens, the check of GitHub's answer, the refusal in `gh-token`. For two Apps too | `src/ports/github/live/request.rs`, `src/ports/github/live/port.rs`, `src/ports/github/live/artifact.rs`, `src/ports/github/live.rs`, `src/service/authz.rs`, `src/ports/github/live/tests/tokens.rs`, `docs/contracts.md` | Test 2 |
| 3 | One App in the config: `reviewer` optional, the same `app_id` twice, `earlier_logins`, and one App in `status`, `doctor` and the key checks. `doctor` checks the installation's grant. One App with a repo is refused at start and reload while review trust is off | `src/config/hosts.rs`, `src/config/load.rs`, `src/cli/live.rs`, `src/cli/doctor.rs`, `src/cli/check_perms.rs`, `src/service/daemon.rs`, `src/service/reload.rs`, `src/service/server/status/github.rs`, `src/ports/github/redact.rs`, `src/ports/github/live/request.rs`, `src/sync.rs`, their tests, `yard.example.toml`, `docs/contracts.md`, `docs/spec.md` | 2; tests 1 and 3 |
| 4 | **Built.** Setup turns review trust on: `yard-setup base` makes `yard-review` and `yard-review-run`, runs `yard review trust-on` once, then issues the `worker:review` token and starts both units; `yard-setup login` covers `yard-review-run`; `yard-setup status` shows trust | `deploy/setup/yard-setup`, `deploy/setup/review-worker.toml`+, their tests, `deploy/INSTALL.md`, `docs/design/setup.md` | Row 4 of setup.md section 8 |
| 5 | Setup makes one App; the install guide says one, with two as a choice, and has the move and the way back | `deploy/setup/yard-setup`, its tests, `deploy/INSTALL.md`, `docs/design/setup.md` | 3, 4; row 6 of setup.md section 8 |
| 6 | The one-click form in `yard-setup key github-app` | `deploy/setup/yard-setup`, its tests, `docs/design/setup.md` | 5; test 5 |

A `+` marks a new file.
Ticket 2 needs a test that fails if any token is asked for without permissions, and one where GitHub's answer lists more than was asked.
Ticket 3 needs a test that a config with two Apps behaves as before, and one that one App with a repo is refused while review trust is off.
Ticket 4 needs a test that a second run of `base` neither runs `trust-on` nor issues the token again.

### Review trust comes from the worker's receipt

- Only `worker:review` may append `review.done` and `verify.done`: one from a lane, worker or role token is refused.
  Admin's is written with its real actor and does not count, and nor does one whose job has no receipt.
- `yard review trust-on` (admin) is refused while `enforce` is not `on`, while `yardd` runs jobs as its own children, while the store holds any `worker:review` token or event, or while a configured repo allows auto-merge.
  It writes the switch; config load then refuses `enforce` other than `on` and in-process jobs.
- Before `trust-on`, reviews and verifies run and post as they do on a lane host.
  After it, the conductor's review and verify steps wait on the review worker's events instead of running the jobs.
  A ticket past review at `trust-on` is reviewed and verified again on the same head; no drain is needed.
- A mark `yardd` writes before or around its send cannot prove the send, so the review worker's own answer is what proves a review job was launched.
  A pass that began before `trust-on` is stopped by a counter that `trust-on` raises, checked under one lock by every act that posts the status or merges, since draining every pass needs a quiet moment the dispatcher never promises.
  A request sent before `trust-on` that GitHub finishes after it stands, as an act under the old rule.

#### The receipt

| Item | Rule |
|---|---|
| What it is | A row in `review_receipts`: the job's id and key, the ticket, the repo, the head the order names, the connection it came over, and the time |
| When it is written | Only in the handler of a message from the review worker, on a connection whose token resolved to `worker:review`: a `started` that answers a `launch` for that id and key, a `find` answer that gives a handle for them, or a `result` answer for them. Nothing on the sending side writes it |
| The nonce | Each order to the review worker, for a review, a behaviour review or a verify, carries a nonce `yardd` makes for that launch, 16 random bytes, kept on the job row with the head the order names. The worker keeps the order in the job dir and returns the nonce and the head in `started` and in every `find` and `result` answer for the job. The nonce is a question, not a grant: holding it on the job row authorizes nothing |
| What it is checked against | The job row `yardd` holds: the id and key exist, the job's kind is one the review worker runs (review, behaviour review and verify), `yardd` has not yet recorded its end, and the answer's nonce and head equal the row's. A job left on the worker from an earlier order or an earlier head answers with that order's nonce, matches nothing, and writes no receipt. A `started` for a job `yardd` never ordered writes no receipt and is recorded as `review.receipt_refused` |
| The early return | When `find` says the job exists, the start may return at once; the receipt comes from that `find` answer, when its nonce and head match. With no answer, or an answer for another order, there is no receipt |
| A restart of `yardd` | Receipts are rows, so one written before the restart stands. A launch sent with no answer before the exit has none; after the reconnect, `register.jobs` and `find` give the answer and the receipt is written then |
| The mark | No column or flag written at the send has any part in a grant |

#### What a receipt allows

| Act | Rule |
|---|---|
| `gh-token` for `worker:review` | Granted only when the request names a job with a receipt, that job has not ended, the request comes over a `worker:review` connection, and the repo asked for is the receipt's. The token reads contents and nothing else. Anything else is refused and written to `github_calls` as `refused` |
| Counting a review | A `review.done` or `verify.done` counts toward `yard/review` only when its actor is `worker:review`, its job has a receipt, and the head it names is the receipt's head. One without a receipt is kept with its real actor and does not count |
| A review left from before `trust-on` | It has no receipt and gets no token and no count, whatever its state |

#### The fence around `trust-on`

| Item | Rule |
|---|---|
| The counter | `review_trust_epoch` in the store: 0 until `yard review trust-on`, which raises it in the transaction that writes the switch |
| The lock | One lock in `yardd`, the review gate, held shared or alone. Posting `yard/review` and starting a merge each hold it shared from their check to the end of their call to GitHub, so they do not wait on each other. `trust-on` holds it alone while it writes, so it waits only for the posts and merges already under way. A call to GitHub made under the gate ends within the GitHub adapter's time limit, a constant of 30 s (`limits.github_timeout_secs` is not read yet) |
| What the fence covers | What `yardd` decides and sends after `trust-on`. A post or a merge `yardd` sent before `trust-on` is an act under the old rule whenever GitHub finishes it, as it would have been a second earlier: `trust-on` does not reach back. So `trust-on` waits, holding the gate alone, for every call under way to return or time out, and nothing sent before it is chased afterwards |
| Who acts on the status | `yardd` alone merges on `yard/review`. A late `success` from before `trust-on` can sit on GitHub as a passing check, and `yardd` will not merge on it, so nothing else may: GitHub's auto-merge is off on every repo `yardd` gates, and no other tool is told to trust the status. `yard review trust-on` reads each configured repo and is refused, naming it, while one allows auto-merge; `yard doctor` reports the same afterwards, asking `yardd` (which holds the App key) and not reading GitHub itself. A head whose status has no recorded counter (a post is recorded before it goes out, so a missing record at the merge, or a head the record held before `trust-on` that has no review by the review worker since) is not merged on that status: review and verify are asked for again on it. A person who merges by hand on a stale check is outside this rule, as any merge by hand is |
| A pass | Reads the counter with its events. Before it posts `yard/review` or merges, under the gate, it reads the counter again; if it moved, the pass does neither, records `review.pass_fenced`, and ends. The next pass reads afresh |
| A status already posted | Each `yard/review` that `yardd` posts is recorded with the counter's value. A merge is refused while the status on its head carries a lower value than the counter, or no recorded value at all, as one posted before this change or posted just before `yardd` stopped without recording it: the conductor asks for review and verify again on that head, as for a ticket past review when `trust-on` runs |
| After `trust-on` | The status is posted only from counted records, as section 5 says |

Where this shows elsewhere:

| Where | Change |
|---|---|
| Store | Table `review_receipts`; `review_trust_epoch`; the counter's value on each recorded `yard/review` post |
| Events | `review.receipt` (job, repo, head), `review.receipt_refused` (id, key, why), `review.pass_fenced` (ticket, what it was about to do) |
| worker.md section 2 | A review or verify `order` gains `nonce`. From a `review` registration, `started`, a `find` answer with a handle and a `result` answer carry `nonce` and `head`, and each is the receipt; `result` needs no handle |

UNVERIFIED: that the two Apps' installed permissions match the lists above.

## 6. Migration

Each step ships alone and leaves lanes running, except where step 5 says otherwise.
Mac lanes start only at step 8; before it, the Mac runs no yard lane.

1. Tokens exist, nothing is refused.
   `tokens` and `audit` tables, claim `gen`, `yard token` commands, the `token` field, the CLI's token lookup, actor resolution.
   `[identity] enforce = "off"`.
   `yardd` logs each request's actor.
2. Roles carry tokens.
   Admin issues three role tokens; each role's config gets `[client] token_file`.
   `enforce = "warn"`: a `--by` that differs from the actor, and every request the table would refuse, is logged.
   Run a day and read the log.
3. Lanes carry tokens.
   Lane tokens at launch, through `YARD_TOKEN`.
   Still `warn`.
4. Keys move behind yardd on yardd's host.
   `key_credential`; `gh-token` and `yard credential` over the socket.
   The Mac keeps its keys; nothing of yard's uses them.
5. Lanes leave yardd's uid on yardd's host.
   `yard-worker` and `yard-lane`, the worker and runner units, the socket group; every check and job, review and verify included, runs in the runner.
   Until this step a check's build script can read the store and keys and is admin, so it may have issued itself tokens.
   The step ends, with no lane live, with `yard token revoke --all` and fresh role and worker tokens; it is the one step that stops lanes.
6. Enforce.
   `enforce = "on"`: a request with no token from a non-admin uid is refused, the table in section 1 is enforced, `--by` must match.
   `yardd` refuses this setting while it still runs jobs or checks as its own children, so it cannot precede step 5, and while any role session would still run as `yardd`'s user (section 3, A Unix user per role).
   Rollback is one config line, refused while review trust is on (step 7).
7. Reviews out of lanes' reach.
   `yard-review` and `yard-review-run`, the review worker and runner units.
   Admin runs `yard review trust-on`, then issues the `worker:review` token; from then `yardd` posts `yard/review` only from that worker's records.
   `trust-on` is refused while `enforce` is not `on`, while `yardd` runs jobs as its own children, or while the store holds any `worker:review` token or event: none can be genuine before this step, so one means the store was forged while jobs were admin.
   Before this step no review record counts.
8. Network API.
   `POST /v1/command` behind `tailscale serve`; the Mac worker and Mac lanes use it, and get GitHub tokens from `gh-token` over it.
   Once they do, delete both keys from the Mac.
9. Passkey.
   With the console (spec 7, stage 3).
   Sign-in is by passkey from the start.
   `[console] signed_writes` stays off through steps 1 to 5; once step 6 is done the owner chooses whether to turn it on.

Answers recorded in session before lives (section 4a, A record has a life) read as `once`, and their time counts from the write.
They are shown with "(recorded before lives)".
At the first start after the upgrade, `yardd` sends each recording role one alert listing its old records that still hold.
A role whose old record states a rule records it again with `--life standing`.

## 7. Threats considered

- A lane reads or edits another lane's worktree, or takes its lane token: possible with one `yard-lane` user, and accepted (section 3); it can then act as that lane with the lane permission set, recorded under the victim's name; pushes show in the victim's diff and review.
- A lane posts as a role: its lane token resolves to `lane:t-123`; a stolen role token is refused from the lane uid and over the network.
- A lane approves itself: no lane can reach the reviewer key (with one App, no lane's token can write a status: section 5, "One App in place of two"), and `yardd` posts `yard/review` only from records whose actor is `worker:review`.
  That token sits with `yard-review`; the jobs run as `yard-review-run` on a commit fetched from GitHub.
  Review records count only from migration step 7, after no job is admin (step 5) and every rule is enforced (step 6).
  Before step 7 the status is posted from every review record, which a lane can tamper with.
- A verify job's repository code reads the review worker token: it cannot; the job runs as `yard-review-run`, which holds no yard token.
  It can shape its own job's verdict, which `yardd` binds to that one ticket and head; that is the prompt-injection case below.
- A role session reads another role's token and ratifies its own decision: possible for a role with no account set, whose sessions share yardd's owner uid and admin access.
  Setting its account closes it (section 3, A Unix user per role).
- A lane lifts a brake: lane `unpark` excludes `round_limit`, `spend.stopped`, `questions` and `surveyor`.
- A lane reads the worker token of yardd's host: it cannot; the token sits with `yard-worker`, and the lane reaches only the runner, which holds none.
- A stolen worker token: the thief can run tickets claimed for that host, push lane branches, open PRs and comment, all through the rulesets; it cannot post `yard/review`, record an owner answer, issue tokens or edit workflows.
  `yard token list` shows its use; `yard token revoke --identity worker:<host>` ends it; it expires in 30 days at most.
- A Mac lane reads the Mac worker token or uses the owner's account: it cannot; Mac lanes run as `yard-lane`, which cannot read `yard-worker`'s home or enter the owner's, and the owner's Keychain is not open to a daemon user (section 3, t-1254).
  A host whose lanes run as the owner's account is narrowed by section 3's `only_marked` rules.
- A stolen lane token: dies with the claim; a later claim on the same ticket has a new `gen`, so the old token never comes back; meanwhile it posts and pushes in that lane's name only.
- A check's build script reads the store or keys, or acts as admin: true on yardd's host before migration step 5; removed by that step, which revokes every token issued before it; enforcement and review trust are refused until then.
- A lane's git asks the credential helper for another host or repo: the helper answers only `https://github.com/<owner>/<name>` for a configured repo, and `gh-token` limits a lane to its ticket's repo.
- A role is talked into admin actions: possible today because role sessions share yardd's uid and have admin access (section 3).
- A role ratifies its own decision: ratify refuses when the actor wrote the decision.
- A role writes an owner answer: owner answers need the owner's session, which only a passkey sign-in makes, and with `signed_writes` on a keep-list approval needs a fresh assertion; no token can make either.
- Replay of an owner button press, including two submissions racing: the challenge expires in 2 minutes, is bound to the action's hash, and is consumed by a conditional delete in the action's own transaction, so only one submission runs.
  This holds with `signed_writes` off too: the challenge is issued and consumed the same way, and only the assertion is left out.
  Enrolment codes and token rotation use the same conditional update.
- A link sent to the owner by someone else, asking them to approve an app (section 4, not built): approving gives the sender nothing.
  The code goes only to a loopback port on the computer whose browser approved, and collecting needs the verifier as well.
  `/approve` refuses to open from a link on a web page, and shows a check code the owner's own app does not.
  What stays: a program already running on the owner's own computer, under any user, can start a request, listen for the answer and get the link opened.
  If the owner approves it, it has a session for up to `session_days`, which only revoking the approving passkey ends.
- A photographed QR code (section 4, not built): the code works once, for 10 minutes, and only from the tailnet, and once the owner's phone has used it the photograph is worth nothing.
  What stays: someone on the tailnet who scans it first adds their own device.
  The owner's own scan is then refused and the alert names the new device; removing it ends its sessions.
- A second app on the owner's computer (section 4, not built): one that catches the answer on loopback has a code without the verifier, and trying it uses the code up.
  What stays: a program running as the owner's own user can read the app's memory or its kept token, or show a false sign-in of its own; nothing here stops it.
- A replayed answer (section 4, not built): the approval's code works once, for at most 60 seconds, for one verifier, and is deleted in the transaction that makes the session, so of two submissions one runs.
  The passkey's assertion is over a challenge that is used once and names this approval.
- A stolen session used to add a device (section 4, not built): refused.
  A code is issued only with a fresh passkey assertion over that request, whatever `signed_writes` says.
- Cross-site request to the console: `SameSite=Strict` cookie, the `Origin` and `Host` checks, JSON-only writes, and, with `signed_writes` on, a fresh assertion on every signed write.
- A script injected into the console page, or a phone taken while signed in: it can make session writes (a reply, a note, an ordinary answer) under the owner's name for up to `session_days`; with `signed_writes` on it cannot make a signed write, so no keep-list approval and no button; with it off it can make any owner write, which is accepted while the store itself is not walled off from the roles (section 4).
  `yard owner revoke` ends the sessions.
- Token in a log or the nightly dump: the store holds hashes only; `yardd` never logs a request's `token` field; leak-scan matches `yard_`.
- A lane deletes or force-pushes another's branch: a ruleset blocks force-push on every branch and deletion outside `yard/*`; a deleted `yard/*` branch is restored from its PR.
- Prompt injection inside a reviewed diff, or repository code a verify job runs that fakes its results: not solved here; cross-family review is the mitigation.
- A dead `yardd`: workers and lanes cannot get tokens; SSH stays the fallback (spec 4.8).

## Owner's steps

Credentials and settings this design needs, all on the keep list: create `yard`, `yard-worker`, `yard-lane`, `yard-review`, `yard-review-run` and one `yard-role-<name>` per role on yardd's host, each with its own group, and the socket group; move the `fiber-qa` key and its settings to Fiber's account and, once login and a test push work there, remove the key from `yard`'s (section 3); log the lane, review-runner and role users in to each harness they use; move both App keys to the root-owned credentials directory and delete them elsewhere; grant the agents App `workflows` write; set each role's `may` grants in the config; issue the role tokens and the first worker tokens as admin, and an owner token for each place the owner's sessions run `yard job run`, and again after migration step 5; run `yard review trust-on`; `tailscale serve` for the console; enrol the passkey; while `signed_writes` is off, sign in to the console only from a browser or profile that no agent tool drives; the force-push and deletion ruleset.

## Old amendment numbers

See [review trust comes from the worker's receipt](app-keys-and-threats.md#review-trust-comes-from-the-workers-receipt) and [a worker's token on its link](tokens.md#a-workers-token-on-its-link).
