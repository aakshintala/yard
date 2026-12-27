# What people do with yard, and how much each is tested

Status: draft, for the owner to correct. No test is deleted because of this list until it is agreed.

Yard has two kinds of user: the owner, in the app, and the roles and jobs, on the command line. A test checks what one of them means to happen, not how the code does it.

How much each line is tested depends on what happens if it breaks:

- **Thorough**: real harm. Work is lost, a secret leaks, a refused action happens, money is wasted, work quietly stops, or someone is told something untrue. Every odd case we can think of is tested.
- **One**: someone can't do what they need to. One start-to-finish test.
- Anything that is only annoying or looks slightly off is not on the list and gets no test.

Whatever a line's grade, a wrong number, a wrong state, old information shown as current, or "sent" when it wasn't is real harm and is tested thoroughly.

## The owner, in the app

1. **Sign in, and stay signed in.** Thorough. If it broke: the owner is locked out, or someone else gets in.
2. **See what needs an answer, what is unread, and the counts.** Thorough. If it broke: something is missed, or the counts stop being trusted.
3. **Answer a question, or approve something.** Thorough. If it broke: work goes ahead on an answer nobody gave.
4. **Read a thread.** Thorough. If it broke: a decision is made on old or missing messages.
5. **Start a thread, reply, or attach a file.** Thorough. If it broke: words are lost, or shown as sent when they weren't.
6. **Follow a ticket to its merge.** Thorough. If it broke: it shows the wrong state.
7. **See spend, quota and reports.** Thorough. If it broke: decisions rest on wrong numbers.
8. **Get a notification and open it.** One. If it broke: the owner finds out late.
9. **Search, and find an old thread.** One. If it broke: there is no way back to something.
10. **Tidy up: dismiss, mark read, rename, move or hide.** One. If it broke: what matters is buried.
11. **Change a setting.** One. If it broke: it doesn't take effect.
12. **Restart a role, or stop a machine's work.** One. If it broke: something going wrong can't be stopped from the app.
13. **Set up the app on a new device.** One. If it broke: that device can't be used.

## Roles and jobs, on the command line

14. **Read the board, a ticket or the records.** Thorough. If it broke: they act on something untrue.
15. **Post, reply, or ask the owner something.** Thorough. If it broke: a message is lost or goes to the wrong place.
16. **Record a decision or the owner's answer.** Thorough. If it broke: work follows the wrong rule.
17. **Be refused what they may not do.** Thorough. If it broke: a job merges, spends or reads secrets it shouldn't.
18. **Finish a job and hand over its result.** Thorough. If it broke: finished work is lost.
19. **File, edit, hold or restart a ticket.** One each. If it broke: work stalls or starts wrongly.
20. **Set a reminder, or wait for an event.** Thorough. If it broke: work quietly stops.
21. **Build and test in a shared slot.** One. If it broke: everyone queues.

## Yard, with nobody watching

22. **Take a ticket from filing to merge.** Thorough. If it broke: nothing ships, or the wrong thing merges.
23. **Restart or update in the middle of a job.** Thorough. If it broke: work or messages are lost.
24. **Back up and restore.** Thorough. If it broke: everything is lost.
25. **Retry when GitHub or a model fails, and stop at a spend limit.** Thorough. If it broke: work quietly stops, or money is wasted.

## Proving the tests before deleting others

Past bugs are put back to see whether the start-to-finish tests catch them. Only a bug that a user could have noticed counts: for each, say what went wrong for the person or job using yard. If the only answer is "a test failed" or "the code did it differently", leave it out.
