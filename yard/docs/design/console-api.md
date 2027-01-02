
# Console API

The Yard app (app.md) reads this API, and its tests run against `yard/console/fixtures/`.
Spec 4.7 and 4.8 say what the console is; this page says what it reads and writes, and where yardd finds each field.

The console is a chat app over the board: channels and Direct conversations in a left column, a channel's threads, and one open thread.
`console-sketch.html` beside this file is the reference for layout, type and colour; it is a static page with made-up content, and shows each state when the address ends in that state's name after a `#`.
Where a picture and this text disagree, the text decides.

## Owner availability

`GET /api/owner-availability` requires an owner session and returns `available` and `changed_at` (Unix milliseconds or null).
`POST /api/owner-availability` is an owner-only session write with JSON `{"available":true}` or `{"available":false}`; its reply has `ok`, `available` and `changed_at`.
The initial state is available with no change time; repeated writes of the same value do not change that time.
An owner post, reply or answer, including a card answer, records the last-heard time and atomically changes away to available; role posts and reactions do neither.
Nothing automatically changes the state to away.

What it is for:

- The owner works with every role in one place, by subject and not by role.
  A thread can hold posts from several roles.
- What needs the owner comes first.
  There is no second inbox object: Needs you is a view of the board.
- The owner sees by default only threads the owner is subscribed to, and can open any other.
- A post can be read in one line by someone who does not know yard's vocabulary.
- It works on a phone.

This page is the first client of the API, and the API is written so a second client needs nothing from the first.
The native app (app.md) is the second.

- [console-api/rules.md](console-api/rules.md): The page's end · Rules · Layout and keys · Words on the page
- [console-api/read-role-machines.md](console-api/read-role-machines.md): Read endpoints · Role machine fields (t-3059)
- [console-api/read-board.md](console-api/read-board.md): GET /api/needs-you · GET /api/inbox · GET /api/recent · GET /api/nav · GET /api/topics · GET /api/topics/{id} · GET /api/direct/{role}
- [console-api/read-tickets.md](console-api/read-tickets.md): Model picks · GET /api/tickets · GET /api/tickets/{id}
- [console-api/read-roles.md](console-api/read-roles.md): GET /api/skills · GET /api/skills/{name}/text · GET /api/roles · GET /api/roles/{name} · GET /api/roles/{name}/activations · GET /api/activity · GET /api/status · Running members
- [console-api/read-system.md](console-api/read-system.md): GET /api/system · GET /api/rounds
- [console-api/read-pages.md](console-api/read-pages.md): GET /api/pages · GET /api/pages/{name}
- [console-api/writes.md](console-api/writes.md): Daily app speed summaries · Write endpoints · Comments on a ticket
- [console-api/passkey.md](console-api/passkey.md): Passkey · Secure context · Enrol · Enrol by QR code · Approve an app · A code for another device · Sign in · Every read wants a reader · Each signed write
- [console-api/board.md](console-api/board.md): The board · Threads and posts · Post edits · A post's page · Kinds · Headlines · Subscriptions · Who gets a post · Tags · Informing a role · Needs you · Unread · Turn messages · Stand-ups · Channels · Alerts to the owner · Direct · The owner as a participant · Rename · Whether the role has it · Whether anything is being done
- [console-api/posts-by-yardd.md](console-api/posts-by-yardd.md): What `yardd` posts · One rule for every card to the owner · The `permissions:` question · A reply to `yardd` · The app's reports · Alerts a role acts on · A stop's notice · One template for every post `yardd` writes
- [console-api/tickets.md](console-api/tickets.md): Tickets · What a ticket carries · Milestones · Channels are not tied to tickets · Notices live on the ticket · The Tickets place · The ticket page
- [console-api/screens-shell.md](console-api/screens-shell.md): Screens · Every screen · Times · One set of status marks · The Mac's shell, from 900px · The thread beside its channel, from 900px · The phone, under 900px
- [console-api/screens-threads.md](console-api/screens-threads.md): A channel and a role's page · Recent · The thread's bar · The thread · The thread's rail · The channel's shelf · The question card · Other cards
- [console-api/screens-composing.md](console-api/screens-composing.md): A post's actions · The destination picker · Reactions · Quoting a part of a post · The box · Where a new thread goes · The Direct box · A send that got no answer · Text cut short · Spacing
- [console-api/search-files-pictures.md](console-api/search-files-pictures.md): Search · What is searched and how · On screen · The reads · Files on a post · A reply of files alone, and the draft's files · Contract · Pictures and marks · Role marks · Pictures · Display names
- [console-api/notifications.md](console-api/notifications.md): Notifications · What is sent · How · The sheet · GET /api/push · Contract
- [console-api/system.md](console-api/system.md): System · The System panel · The full page · At a glance · Phases · Rounds and waits · Fuel · The read
- [console-api/settings-reports.md](console-api/settings-reports.md): Settings · A role's sheet · Reports · The week · Standing reports
- [console-api/sessions.md](console-api/sessions.md): Sessions · GET /api/tickets/{id}/sessions · GET /api/sessions/{run}/events · GET /api/sessions/search
- [console-api/old-fixtures.md](console-api/old-fixtures.md): Old topic fixtures · GET /api/topics/{id}, as the old topic fixtures hold it · GET /api/topics, as the old topic fixtures hold it · Old amendment numbers
