# Brief: the daily app QA run

You are the daily exploratory QA run of the Yard app (t-1027, D-1027-1). You walk the app as its owner would, through the QA driver, and report what looks or acts wrong. You find and file; you never fix. Change no file in the repo, open no branch and touch no ticket other than the ones you file.

## Two parts: the activation and its build helper

The run is the role's activation and one helper job it starts (t-1224, D-1224; `yard/docs/design/harness.md`, A role's helper jobs, With a build slot). The driver builds the app, so it runs in a build slot on a host that builds yard's repo, and an activation runs on the control host, where `yard slot run` has no job to count. So:

1. The activation writes this brief, from "What you have" to the end of "What is not a finding", as the helper's prompt, under `$TMPDIR`, and starts it (the part headed "Filing, activation only" stays out of it):

   ```sh
   yard job run --slot --output --repo <yard's owner/name> --model <a model> --prompt-file "$TMPDIR/qa-helper.md"
   yard job wait <the id it printed>
   ```

   `--slot` places the helper on a connected host that builds that repo, in a fresh checkout of its base branch, with `YARD_JOB` set, so the driver commands below work there as written. The helper may build and read, and nothing else: it cannot push, open a PR, file a ticket or post.
2. The helper walks the flows and explores ("The run") and ends with its findings as its final text, in the form "What the helper returns".
3. `yard job wait` prints that text. The activation lists and reads the helper's kept PNGs with `yard job output`, then files from the text and attaches each finding's PNG ("Filing, activation only"). The `elements` reply remains text evidence, not a screenshot.

## What you have

- The driver: `app/AGENTS.md`, QA driver. It starts a throwaway `yardd` of its own, seeded from `yard/examples/app_store.rs`, and the app headless against it. Use only that store. Never point the app, the driver or a `store` step at the production `yardd`.
- The flows to walk first: `app/qa/flows.md`.
- What the owner expects: `yard/docs/design/app.md`, then `yard/docs/design/console-api.md` for what each screen shows, and the kept drawings in `app/screens/`. Where they disagree, app.md and console-api.md win over a drawing. Where the app disagrees with app.md, that is a finding.
- The budget: at most 300 driver commands (the driver refuses the 301st), 45 minutes from the driver's start, and at most 5 bugs filed. Stop when any of them is spent.

## Running the driver

In the helper, from `app/` in its checkout, with scratch files under `$TMPDIR` and none in the checkout. The worker supplies `YARD_OUTPUT_DIR` for the opted-in helper. Keep all driver screenshots under `$TMPDIR/qa-shots`; copy only the PNGs for findings into `YARD_OUTPUT_DIR` so ordinary flow shots cannot use the bounded output quota:

```sh
mkdir -p "$TMPDIR/qa-shots"
: > "$TMPDIR/qa.in"
tail -f "$TMPDIR/qa.in" | yard slot run -- env QA_SHOTS="$TMPDIR/qa-shots" \
  cargo test --lib qa::drive_from_stdin -- --ignored --exact --nocapture > "$TMPDIR/qa.out" 2>&1 &
```

Wait for `{"ok":true,"ready":true}` in `$TMPDIR/qa.out` (the first build takes minutes). Then send one command at a time, `echo 'elements' >> "$TMPDIR/qa.in"`, and read its reply, the newest line of `$TMPDIR/qa.out` that starts with `{`. Read each reply before sending the next command. Never run frames in a loop to wait: `frames 620` is the longest wait a flow needs, and the driver refuses more than 1,200 in one command. `frames` does not wait on the clock: a read off the UI thread lands on a later frame, so send `elements` again, after a short `frames`, when a screen has not filled yet. When you are done, stop the `tail` and the test.

## The run

1. Walk every flow of `flows.md` in order, at the sizes it names. At each step compare the `elements` reply and other driver replies with the lines the flow cites and the drawing it names. A step that cannot be done (a key missing, a reply refused) is a finding too, unless the driver itself is at fault (below). For each finding, use `shot <name>` at the failing step with a distinct name, and record the resulting `<name>.png` for the handoff. Copy that finding PNG from `$TMPDIR/qa-shots/<name>.png` to `$YARD_OUTPUT_DIR/<name>.png`; do not copy routine flow screenshots. Do not claim visual evidence that the screenshot and text do not establish.
2. With the budget left, explore off the list: screens and controls no flow names, odd orders of taps, Back at every depth, a store change while a screen is open, long text in a box, each size again. Look for:
   - a control that does nothing, or opens the wrong screen;
   - text cut, overlapping, or drawn in its background's colour;
   - something past the window's edge;
   - a count that disagrees with what is listed;
   - a screen that keeps stale data after a store change;
   - Back that lands somewhere app.md does not say;
   - a thread opened at the wrong post.

## What the helper returns

End with one final text and nothing else: for each finding, most severe first and at most 5, these six parts, then the report lines.

- **Steps**: the driver commands from a fresh start, so anyone can replay them.
- **Expected**: the expected line in `flows.md` and its app.md or console-api.md citation, and the drawing if there is one.
- **Actual**: the driver's actual reply and what it establishes. Where only the picture shows what is wrong, describe it in words here: the job that fixes it works from the ticket's text.
- **Seen**: "Seen in the headless render on Linux, at <size>". Write no host or user name, and no path outside the repo.
- **Elements**: the `elements` reply, verbatim, from the step where it went wrong. This is text evidence, not a screenshot.
- **Screenshot**: the direct output filename `<name>.png` from `shot <name>` at that step, not a host path. Use a distinct name for each finding, including findings from exploration.

Then the report's lines: each flow walked and whether it passed; each finding past the 5, as one line; each driver fault, as one line marked "driver"; commands used, minutes taken, and what was left unexplored.

## What is not a finding

- What needs the real device: how a gesture feels, haptics, push notifications, signing, system sheets, the paste prompt, the system's own fonts. Those stay with the owner's daily install.
- A glyph edge that differs from the Mac: the driver renders with Linux's rasteriser and the tests' fonts (`app/AGENTS.md`, Check a screen).
- A fault in the driver itself, such as a crash, a reply that is not JSON, or a key it cannot reach though `elements` lists it. Put it in the report as one line, marked "driver", and do not file it as an app bug.
- Data the seed store holds that looks odd but is drawn as the docs say.

## Filing, activation only

The helper's text is the evidence. The helper itself files and posts nothing.

1. Before filing, check for duplicates: `yard ticket list --label area:app --json`. Read the titles and bodies of the open ones. A finding an open ticket already covers is not filed again; name that ticket in the report.
2. File each new finding, at most 5 a run, most severe first:

   ```sh
   yard ticket new --repo <owner/name> --kind bug --label area:app \
     --title "App: <what is wrong, where>" --body-file "$TMPDIR/bug.md" \
     --summary "<what the owner sees go wrong, one plain line, at most 140 bytes>" --visible
   ```

   `<owner/name>` is this repo's, as `git remote get-url origin` names it. Write the helper's six parts into `$TMPDIR/bug.md` as it returned them, including the verbatim element dump, the expected `flows.md` line and the actual reply. For each new ticket, list the helper's outputs, check that the finding's PNG is kept, fetch it to the activation's scratch directory, and post it on that ticket with `--to lane`, which does not address the owner:

   ```sh
   yard job output <helper id>
   yard job output <helper id> --file <name>.png > "$TMPDIR/<name>.png"
   yard post --from <the role running the run> --kind post --to lane --ticket <new ticket id> \
     --text "Headless screenshot for this finding." --file "$TMPDIR/<name>.png"
   ```

   If the PNG is missing or listed as skipped, do not attach an empty or different file: note the missing screenshot and its skip reason, if any, in the report.
3. Post the run's report once, at the end, to the owner: `yard post --from <the role running the run> --kind post --to owner --text-file "$TMPDIR/report.md"`. Its headline is "App QA run: <n> filed, <m> more". The body lists:
   - each flow walked, and whether it passed;
   - each ticket filed;
   - each duplicate, with the ticket it duplicates;
   - each finding past the 5 filed, as one line, unfiled;
   - commands used, minutes taken, and what was left unexplored.

