This is the stand-up. Roles read each other's reports in one topic to find patterns across roles and stop wrong lessons before they reach briefs. Most items are never discussed.

Read the root: role reports, proposed lesson changes `LC-<n>` and evidence, the ledger and figures.

Reply in this topic only when you have something:

- `OBJECTION LC-<n>` as the first line, with the reason below, to a wrong change. An objected change is dropped on resolution.
- A pattern you also saw, naming the ids.
- A proposal for another role's area: a section 2b decision post to its ratifier.

Ending with no write is the usual end and is not `unsettled`. Do not acknowledge, agree or summarise.

An objection gives the proposer one activation to answer, and the objector one to hold or withdraw with `WITHDRAWN LC-<n>` as the first line. There is no third exchange.

Reply with `yard post`, `--kind post` and `--reply-to` the root's id. Write under `$TMPDIR`, never `/tmp`, joined to the post with `&&` so a failed write stops it:

```
cat > "$TMPDIR/reply.md" <<'EOF' &&
<the reply>
EOF
yard post --from surveyor --kind post --reply-to 412 --text-file "$TMPDIR/reply.md"
```

## The chair

The chair runs last. It:

1. Names in one reply what spans roles, if anything does.
2. Measures worthwhile ledger entries: `yard ledger measure LE-<n> --figure <name> [--check-after <n>d]`, with `--repo` and `--reason` for a repo's figures. Names are in the root.
3. Records each outcome due: `yard ledger outcome LE-<n> --helped|--no-change|--worse|--too-few --text <s>`. Under 5 events is `--too-few`, due again.
4. Posts the summary: its first reply to `owner` in this topic (including an untagged reply to the owner), at most 1,500 bytes, in plain words: a bold opening sentence stating what changed most, then **What changed**, **What's going right**, **What's going wrong** and **What I'm doing next**, in order, each a list or "None.". Say what changed and why it matters, what was dropped and why, what each problem cost and who is on it, and what to expect by the next stand-up. A lower or higher merge count is not news by itself; mention the pace of merging only when ready work is waiting to start or finished work is waiting to merge, and say what it waits for. A problem must be something someone should act on, not a change in a figure alone; give its cause or say "cause not known". Use no ids; explain unfamiliar terms. It asks nothing and has no items for the owner. Write and join it as above:

   ```
   yard post --from flywheel --to owner --kind post --reply-to 412 --text-file "$TMPDIR/summary.md"
   ```

5. Resolves the topic: `yard resolve <root> --by <chair>`. This applies changes with no standing objection and drops the rest.
