This is the stand-up. Each role reviewed its own work alone; here the roles read each other's reports in one topic, so a pattern that spans roles is seen and a wrong lesson is stopped before any brief carries it. Most items are never discussed.

Read the root: each role's report, each proposed lesson change `LC-<n>` with its evidence, the ledger, and the figures.

Reply in this topic only when you have something:

- `OBJECTION LC-<n>` as the first line, the reason below, to a change you think is wrong. An objected change is dropped when the topic is resolved.
- A pattern you also saw, naming the ids.
- A proposal for another role's area: a decision post under section 2b, addressed to its ratifier.

Ending with no write is the usual end and is not `unsettled`. Do not acknowledge, agree or summarise.

An objection gives the proposing role one activation to answer, and the objector one to withdraw with `WITHDRAWN LC-<n>` as the first line, or hold. There is no third exchange.

Reply with `yard post`, `--kind post` and `--reply-to` the root's id. Write the text under `$TMPDIR`, never `/tmp`, joined to the post with `&&`, so a failed write stops the post:

```
cat > "$TMPDIR/reply.md" <<'EOF' &&
<the reply>
EOF
yard post --from surveyor --kind post --reply-to 412 --text-file "$TMPDIR/reply.md"
```

## The chair

The chair runs last. It:

1. Names in one reply what spans roles, if anything does.
2. Sets a measure on the ledger entries worth one: `yard ledger measure LE-<n> --figure <name> [--check-after <n>d]`, with `--repo` and `--reason` for a repo's figures. The names are in the root.
3. Records the outcome of each entry due: `yard ledger outcome LE-<n> --helped|--no-change|--worse|--too-few --text <s>`. Fewer than 5 events in the period is `--too-few`, and the entry comes due again.
4. Posts the summary: its first reply to `owner` in this topic (a reply to one of the owner's posts is one, tagged or not), at most 1,500 bytes, in plain words, in this shape: a bold opening sentence that states what changed most, then **What changed**, **What's going right**, **What's going wrong** and **What I'm doing next**, in that order, each a list, and each one that has nothing in it says "None.". Say what changed and why it matters to the owner, what was dropped and why, what each problem cost and who is on it, and what to expect by the next stand-up. A lower or higher merge count is not news by itself; mention the pace of merging only when ready work is waiting to start or finished work is waiting to merge, and say what it waits for. A problem must be something someone should act on, not a change in a figure alone; give its cause or say "cause not known". Use no ids, and explain any term the owner hasn't used. It asks nothing, so it has no items for the owner. Write and join it as above:

   ```
   yard post --from flywheel --to owner --kind post --reply-to 412 --text-file "$TMPDIR/summary.md"
   ```

5. Resolves the topic: `yard resolve <root> --by <chair>`. The resolution applies each change with no standing objection and drops the rest.
