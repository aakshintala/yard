# Console mocks

These are the final mock rounds of the console's look, from December 2026. They show what words cannot carry well: spacing, type sizes, weights, density and how the screens feel. Open any `index.html` from disk; no server is needed. Light or dark follows the system setting. All data in them is made up.

## Which one decides what

- `console-api.md` decides behaviour: what a screen holds, what a control does, what the API returns. Where a mock and the doc differ, the doc wins. The role names in the mocks and their INVENTORY files (alder, birch, cedar) are sample names, since the real role names are not chosen (roles.md section 1, Naming).
- The mock decides the look the doc leaves open: sizes, spacing, weights, colours and the order things sit in on screen.
- A look ticket's PR puts its screenshots at 390px and 1280px beside the matching mock, and the reviewer compares them.

`mac/INVENTORY.md` and `phone/INVENTORY.md` list every size, colour token and rule the mocks draw, with the words on screen quoted exactly. Use them for numbers instead of measuring the HTML.

## The files

| File | Draws | console-api.md sections |
|---|---|---|
| `mac/mock-mac.html` | The Mac's shell, a channel, a thread beside it, Inbox, the "+" on Channels; `?pill=1` adds older unread threads and the unread pill | Screens: The Mac's shell, from 900px; The thread beside its channel, from 900px; A channel and a role's page; Inbox; The thread's bar; The thread; The box |
| `mac/mock-space.html` | A work channel three ways, on the Mac shell: today, and a shelf beside the channel holding live tickets and artifacts (`?v=artifacts`) | None yet: exploration, no ruling |
| `mac/mock-tickets.html` | The Tickets place: the list, grouped by milestone, the state menu, the side card | Tickets: The Tickets place |
| `mac/mock-ticket.html` | One ticket's page, parked and with every phase open | Tickets: The ticket page |
| `mac/mock-reports.html` | Reports: Yard, Fiber, the week | Reports |
| `mac/mock-fuel.html` | System: running, paused, down, a machine down, work parked or waiting | System; Fuel |
| `phone/index.html` | The phone, under 900px: Home, the bottom bar, a channel, a thread, Direct, Inbox, search, and the health dot (`?sys=paused` or `?sys=down`). Its sample data is in `phone/fixtures.js` | Screens: The phone, under 900px; Search: On screen |

Not mocked for the Mac: search, Settings (with notification settings and devices), sign-in and starting a new thread.

Not mocked for the phone: Tickets, Reports, System, Settings and starting a new thread are one-line placeholders. Lay out their content from the Mac mocks and console-api.md at phone width. The Send button, question options, the "⋯" menus and most search chips do nothing.

## Out of date

The mocks predate the board's rules (console-api.md, The board). Build these from the doc, not the mock:

- Threads never close. The mocks' "Mark done", "Mute", "Mute channel", the done line ("Yard marked this thread done… A reply reopens it.") and "Reply (reopens the thread)" are gone. A thread's ⋯ holds Rename, Move, Summarise and Unsubscribe (The thread's bar).
- A thread has subscribers, not members. Where the mocks draw member faces, the doc draws the subscribers (The thread's bar; Subscriptions).
- The mocks still draw Inbox as a page; the app has none, and Needs you is a filter of Recent (console-api.md, Recent).
- Needs you is what waits on the owner (Needs you), not what the owner "owes". A stop the owner holds is an entry that opens the ticket's page, not a thread.
- The rail's control sits after the subscribers and before ⋯ in the thread's bar (The thread's rail).
- The phone mock still shows titles in some places. Titles appear only in search results and notifications.
- "Done" on tickets (the Done tab, "N of M done") is a ticket's state and still holds; only threads lost done.
- The ticket page's one long column and its rail of facts (`mac/mock-ticket.html`) are gone. The page has a head and four tabs, and the facts are Overview's Details (The ticket page).
- Reports has no page or left-column row of its own (`mac/mock-reports.html`). It is System's fifth tab; only the mock's report contents still hold (Reports).
