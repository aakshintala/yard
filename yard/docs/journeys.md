# What people do with yard, and how much each is tested

Status: agreed.
No test is deleted because of this list until the start-to-finish tests for that area pass the trial in the last section.

Yard has two kinds of user: the owner, in the app, and the roles and jobs, on the command line.
Whoever runs yard itself, the owner or the chief, also uses the command line.
A test checks what one of them means to happen, not how the code does it.

How much each line is tested depends on what happens if it breaks:

- **Thorough**: real harm.
  Work is lost, a secret leaks, a refused action happens, money is wasted, work quietly stops, or someone is told something untrue.
  Every odd case we can think of is tested, nearly all of them by small tests.
- **One**: someone can't do what they need to.
  One start-to-finish test.
- Anything that is only annoying or looks slightly off is not on the list and gets no test.
  Reviewers do not report a missing test for a claim whose failure would only have that effect; showing something untrue is never in that group.

Whatever a line's grade, a wrong number, a wrong state, old information shown as current, or "sent" when it wasn't is real harm and is tested thoroughly.

## Which kind of test

- **Prefer a small, fast test in memory.**
  Odd cases, permission rules, state changes and wrong input go here.
- **Use a start-to-finish test only to show that the whole path works**: one for each line, and a few more on a Thorough line where the parts could each be right and still fail together.
  It starts the real `yardd`, store and command line or app, with stand-ins only for GitHub, the models and Apple's or the browser's push service.
  An odd case that a small test can check does not get a start-to-finish test.
- **Every test, of either kind, must be worth its running time and its upkeep.**
  Upkeep is the work it causes each time the code changes, even when nothing is broken.
  Remove a duplicate only when another test checks the same behaviour the same way and catches the same fault; name both.
  A test through a different layer stays unless a scratch fault shows the faster test catches it too.
  A test that only pins code shape may go when a behaviour-preserving rewrite would otherwise fail it.
- **A small test stays only if we can name the harm it prevents**, in the words of this list.
  No kind of test is kept just for being that kind: a test about locks or speed stays when it prevents lost work or stopped work, and goes when it only fixes how the code is written.

A CI nextest test that runs past five minutes is stopped and fails the check; the profile guard in `app/tests/test_ci_safeguards.py` covers both workspaces, preventing a stalled test from passing unnoticed (repos.md).

The real-daemon memory test keeps its concurrent-read and backup memory limits and checks the diagnostic routes once in CI.
Its serial timing sweep at the original and doubled history sizes is an ignored, manually run diagnostic; timings are not assertions.

A dispatcher restart test waits for its background backup to finish before restarting and before removing its temporary directory, so the red-main record test checks the record rather than racing two backup writers.

A worker registration test covers a supervisor finishing during the lost-job check, so completed work is not discarded and run again.
The deploy-end restart cases retain their one-build, one-record assertions.

## The owner, in the app

1. **Sign in, and stay signed in.**
   Thorough.
   If it broke: the owner is locked out, or someone else gets in.
2. **See what needs an answer, what is unread, and the counts.**
   Thorough.
   If it broke: something is missed, or the counts stop being trusted.
3. **Answer a question, or approve something.**
   Thorough.
   If it broke: work goes ahead on an answer nobody gave.
4. **Confirm, withdraw or end a recorded decision.**
   Thorough.
   If it broke: work follows something the owner never said, or no longer wants.
5. **Read a thread.**
   Thorough.
   If it broke: a decision is made on old or missing messages.
6. **Start a thread, reply, edit a message, or attach a file.**
   Thorough.
   If it broke: words are lost, or shown as sent when they weren't.
7. **Open an attached file.**
   Thorough.
   If it broke: a harmful file could read what the owner's sign-in can.
8. **Follow a ticket to its merge.**
   Thorough.
   If it broke: it shows the wrong state.
9. **See spend, quota and reports.**
   Thorough.
   If it broke: decisions rest on wrong numbers.
10. **See that yard is down.**
    Thorough.
    If it broke: old information looks current.
11. **Pause yard, stop a ticket's work, or restart a role or a machine's worker.**
    Thorough.
    If it broke: something going wrong keeps running and spending.
12. **Remove a lost device or a key.**
    Thorough.
    If it broke: whoever has it can still get in.
13. **Get a notification and open it.**
    One.
    If it broke: the owner finds out late.
14. **Search, and find an old thread.**
    One.
    If it broke: there is no way back to something.
15. **Tidy up: dismiss, mark read, rename, move or hide, and manage channels.**
    One.
    If it broke: what matters is buried.
16. **Change a setting.**
    One.
    If it broke: it doesn't take effect.
17. **Set up the app on a new device.**
    One.
    If it broke: that device can't be used.

## Roles and jobs, on the command line

18. **Read the board, a ticket or the records.**
    Thorough.
    If it broke: they act on something untrue.
19. **Post, reply, or ask the owner something.**
    Thorough.
    If it broke: a message is lost or goes to the wrong place.
20. **Record a decision, the owner's answer, or a note for a later session.**
    Thorough.
    If it broke: work follows the wrong rule.
21. **Be refused what they may not do.**
    Thorough.
    If it broke: a job merges, spends or reads secrets it shouldn't.
22. **Finish a job and hand over its result.**
    Thorough.
    If it broke: finished work is lost.
23. **File, edit, hold or restart a ticket, or rule on a stopped one.**
    One each.
    If it broke: work stalls or starts wrongly.
24. **Set a reminder, wait for an event, or be woken by a message.**
    Thorough.
    If it broke: work quietly stops.
25. **Build and test in a shared slot.**
    Thorough.
    If it broke: a stuck slot stops all work on that machine.

## Running yard itself

26. **Set yard up, and check its settings.**
    One.
    If it broke: yard can't start.
27. **Add a repo, and bring in its tickets.**
    One.
    If it broke: that repo can't use yard.
28. **Deploy a new version, and roll it back.**
    Thorough.
    If it broke: all work stops, with no way back.

## Yard, with nobody watching

29. **Take a ticket from filing to merge, review included, and keep its GitHub issue in step.**
    Thorough.
    If it broke: nothing ships, or the wrong thing merges.
30. **Decide whether a pull request may merge, including one pushed by hand.**
    Thorough.
    If it broke: broken code merges, or good code is stuck.
31. **Restart or update in the middle of a job.**
    Thorough.
    If it broke: work or messages are lost.
32. **Upgrade the database to a new version.**
    Thorough.
    If it broke: history is lost, or yard can't start.
33. **Carry on when a machine loses its connection in the middle of a job.**
    Thorough.
    If it broke: work is lost, or runs twice.
34. **Back up and restore.**
    Thorough.
    If it broke: everything is lost.
35. **Retry when GitHub or a model fails, and stop at a spend limit.**
    Thorough.
    If it broke: work quietly stops, or money is wasted.
36. **Put a role on a second machine, keep it going through a lost link, and move it back.**
    Thorough.
    If it broke: a role runs on the wrong machine or with another's account, or its messages or record are lost.

## Proving the tests before deleting others

Past bugs are put back to see whether the tests that would remain catch them.
Only a bug that a user could have noticed counts: for each, say what went wrong for the person or job using yard.
If the only answer is "a test failed" or "the code did it differently", leave it out.

Past bugs can't show a danger that hasn't happened yet.
So passing this trial is not enough to delete a test that guards secrets, permissions or saved data: the pull request also names the test that still covers that harm, or says why the harm can't happen.
