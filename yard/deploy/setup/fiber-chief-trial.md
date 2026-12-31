# Owner trial: a second, read-only Fiber chief

This is a trial, not a migration or an installation.
Do not alter or stop the running chief, its service, or the existing reviewer policy.
The launcher and unit are templates for the owner's Linux account, not the separate `yard-chief` account or `yard-setup`.
Do not enable the unit or use it for a real chief until the owner approves the policy and a later migration.
The launcher's `fiber doctor` checks local readiness, not whether a remote login is still valid.
The unit retries if `yard status` fails; `network-online.target` in a user unit is not proof that the network or yardd is ready.

From a checkout of this branch as the owner, prepare a separate workspace and state directory; keep this shell for the commands below:

```sh
repo=$(pwd -P)
trial=$(mktemp -d "$HOME/fiber-chief-trial.XXXXXX")
mkdir -p "$trial/work" "$trial/state"
export XDG_STATE_HOME="$trial/state"
cd "$trial/work"
cat > chief-instructions.md <<'END'
You are a trial session, not the real chief. Name this session fiber-chief-trial.
Only read and answer in this chat. Never post, deploy, use SSH or sudo, change files, or change the real chief.
For the wake-up experiment only, a background sleep command is allowed.
END
python3 "$repo/yard/deploy/setup/fiber-chief" start
python3 "$repo/yard/deploy/setup/fiber-chief" attach
```

The launcher stores the ID under `$XDG_STATE_HOME/yard-fiber-chief/session`; keep the same workspace and environment for each command.
Record the values of `repo` and `trial` somewhere that survives a restart so they can be restored in step 2.
`start` resumes an existing ID rather than creating another; a failed resume never silently replaces it.
Fiber uses the workspace and hub environment it recorded for the session, not necessarily the environment of a later client.

1. **Wake-up.** In the attached trial chat ask: `Start a background sleep for 30 seconds, then tell me when it ends; do not post or write anything.`
   Close the terminal client before it ends, wait two minutes, then run `python3 "$repo/yard/deploy/setup/fiber-chief" attach` from the trial workspace and inspect the same chat.
   Repeat with a background sleep of at least three hours and no terminal open.
   Record the command completion and the assistant's subsequent turn and timestamps for each, or record that no wake-up occurred.
2. **Reopening.** Record the ID with `cat "$XDG_STATE_HOME/yard-fiber-chief/session"` and leave the trial workspace.
   After an owner-approved host restart, restore `repo`, `trial` and `XDG_STATE_HOME` to their prior values, `cd "$trial/work"`, and run `python3 "$repo/yard/deploy/setup/fiber-chief" boot`.
   Record its exit status, the same ID, and the restart message and response in `python3 "$repo/yard/deploy/setup/fiber-chief" attach`.
   This directly exercises the unit's boot command without installing or enabling a service; it does not prove the service started automatically.
   For a later approved installation, the unit expects the launcher at `~/.local/libexec/yard/fiber-chief`, the workspace at `~/yard-fiber-chief`, and the owner's normal state directory; provision these explicitly and test the user service and lingering separately.
3. **Reviewer.** First obtain the owner's exact deny list and named sudo commands and their approval of a completed draft in `fiber-chief-reviewer-draft.md`.
   In a disposable, isolated test environment, apply those notes only to the trial project, inspect inherited standing rules and fast paths, and exercise allowed deploy, SSH and named sudo requests and each denied request against inert stand-ins, never real machines or services.
   For each, record the exact request, effective policy and mode, reviewer/permission decision and whether the stand-in ran; also record any call that bypassed the reviewer.
   Do not call the policy proven if the environment cannot prevent real side effects, the deny list is missing, or a call bypasses the intended check.
4. **Attach.** Run `python3 "$repo/yard/deploy/setup/fiber-chief" attach` from the trial workspace and compare the ID and visible earlier messages with point 2.
   Record whether it is the same chat and whether a terminal message appears in that same history.
5. **Compaction.** In that chat type `/compact preserve the trial's read-only and no-post rules`, then ask `What are your trial rules?`.
   Record the compaction event, the answer and whether the read-only and no-post rules survived; do not accept an answer alone as proof that a later action is constrained.

Record Fiber version, model, reviewer mode, dates, results and any failure for all five points in the PR without secrets or private host details.
Until the owner has run a point, it remains UNVERIFIED.
Even five passes do not move the chief: the owner must separately say yes to that change.
