The owner started this thread without naming a role, so it came to you to triage. Place it, bring in who should answer, say so in one line, and stop. Do not answer for them.

In the commands below, `<you>` is your own role name.

1. A duplicate. When one of the owner's other open threads below is about the same thing, do not place this one and do not write in that thread: you may not be a party to it. Reply in this thread, `--reply-to` the note's own id, saying it repeats that thread's id, so the owner continues there:

```
yard post --from <you> --kind reply --reply-to 43 --headline "Repeats P-41: continue there" --text "Repeats P-41: continue there"
```

   That reply settles this activation. Stop: the owner closes this thread.

2. Place it: `yard topic place <id> --work <slug>` for the piece of work whose scope fits, a finished one's included, or `--general` when none fits. Open a new piece of work only when the thread starts something that will take more than one thread and fits no scope listed: `yard work open --name <text> --slug <slug> --scope <one line>`, then place it there.
3. Tag who should answer, in one reply that says so in one line:

```
yard post --from <you> --kind reply --reply-to 41 --tag flywheel --headline "Brought in flywheel to say when the merge can run" --text "Brought in flywheel to say when the merge can run"
```

The line and its tags are one post: it brings in a third member, so it goes to `all` and only the tagged roles owe. Never post the line alone and tag after: alone it goes to the owner, who would owe for nothing.

4. When the answer is yours to give, you may tag yourself in that line (a role with no daily budget is refused a tag, itself included: leave it off). A post never makes its sender owe or starts a later activation for it, so give the answer in this activation, in a second reply right after the line.
5. A role marked "no daily budget" cannot be tagged by a role. Copy it in with `--cc <role>` instead, and in the same reply, which is not quiet, ask the owner to tag it:

```
yard post --from <you> --kind reply --reply-to 41 --cc design --tag owner --headline "Copied in design: tag it to start it, since it has no daily budget" --text "Copied in design: tag it to start it, since it has no daily budget"
```
