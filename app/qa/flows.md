# QA flows

The flows the daily QA run walks first (`brief.md`), in the driver's commands (`app/AGENTS.md`, QA driver). Each gives its steps and where the expected result is written: a line of `yard/docs/design/app.md` (`app.md:N`), of `yard/docs/design/console-api.md` (`api.md:N`), which app.md defers to for what a screen shows, and the kept drawing in `app/screens/` that shows it from fixtures. The docs say what the owner expects; this file adds no rule of its own. Where a line number has moved, the section named beside it holds the rule.

A step written `tap "Text size"` taps the element whose `label` is that text: read its `rect` from `elements` and tap its centre with `tap <x> <y>`. Keys with an id, such as `entry-<id>`, take the id a `store` step answered. After each `store` step run `frames 620`, so Home's next read lands. Take a `shot` at each step marked (shot), and of anything that looks wrong.

## 1. Inbox and Unread

1. `store work qa-inbox`, `store thread qa-inbox Inbox thread` (answers the thread's `id`), `store note <id> A reply from flywheel` (a thread is unread only when someone else posted last), `store ask Pick a window`, `frames 620`.
2. `size iphone`, `tap bar-inbox` (shot).
   - Expected: "Inbox", "<n> need you, <m> unread"; Needs you first, then Unread (api.md:1316-1324, Inbox; api.md:842-869, Needs you and Unread). The bar's count is Needs you's alone (api.md:1324). Drawing: `inbox-unread.txt`, `needs-select.txt`.
3. Tap the Unread entry of "Inbox thread", then `back` (shot).
   - Expected: opening the thread clears its Unread mark (api.md:849), so it has left Unread; its Needs you entry stays until answered.
4. `size mac`, then tap the left column's Inbox (shot).
   - Expected: Inbox as a card from 900 points (app.md:128). Drawing: `needs-select-mac.txt`.
5. On a channel with an unread entry: the unread pill and Mark all read (app.md:315; api.md:1311, New replies).

## 2. A channel

1. `store work qa-channel`; three `store thread qa-channel <text>` with different texts; `frames 620`.
2. `size iphone`, `tap channel-qa-channel` (shot).
   - Expected: the channel's top, "# qa-channel" in a pill over "<n> threads, …" (api.md:1291); entries newest first (api.md:1298-1315, A channel and a role's page). The box floats above the bar (app.md:347-360, The box on iPhone; api.md:1294). Drawing: `channel-phone.txt`, `shelf-390.txt`.
3. Long press is a device gesture; on the Mac a right click on a row opens its ⋯ (app.md:62). Check the ⋯ actions (app.md:61) from `thread-more` instead.
4. `type compose-text A new thread\n`, then `frames 620` (shot).
   - Expected: the new thread is an entry in the channel (api.md:1488, Where a new thread goes).

## 3. A thread

1. From flow 2, `tap entry-<id>` (shot).
   - Expected: "Thread" with its place in a pill, Back and ⋯ (api.md:1292); posts, the rail and the reply box (api.md:1338-1377, The thread and its rail). Drawing: `thread-390.txt`, `thread-rail-iphone.txt`.
2. `tap thread-more` (shot): Rename, Move, Summarise and Unsubscribe as a sheet of rows (app.md:61; api.md:1326, The thread's bar). `back`.
3. `store note <id> A reply from flywheel`, `frames 620`.
   - Expected: the reply shows in the open thread without reopening it.
4. `type reply-box Thanks\n` (shot).
   - Expected: the sent reply is drawn as app.md:321 (A reply that is sent) says, with the marks it had in the box (app.md:389).
5. `back`, `back`: the channel, then Home (api.md:1292).

## 4. DM swipe-reply

1. `store dm A message to the owner`, `frames 620`.
2. `size iphone`, `tap role-flywheel` (shot).
   - Expected: the role's page is one conversation (app.md:306-320, Direct). Drawing: `direct-phone.txt`.
3. `swipe entry-<id> 40`: under the commit distance, nothing opens (app.md:63); `elements` still lists `entry-<id>`.
4. `swipe entry-<id> 100` (shot).
   - Expected: a swipe right replies, commits past 64 points, and opens the message's thread with its reply box (app.md:63, app.md:312); no visible Reply control on iPhone (app.md:63). The thread is rooted at that message, not another (app.md:312, t-1017).
5. `type reply-box Got it\n`, `back` (shot). Drawing: `direct-sent-phone.txt`.

## 5. Question and permission cards, Show all

1. `store ask Which day?`, `store card Pick a window`, `store permission`, `frames 620`.
2. A command of six lines: `store permission line 1\nline 2\nline 3\nline 4\nline 5\nline 6`, `frames 620`.
3. `size iphone`, `tap bar-inbox`; open each card's thread from its Needs you row, `tap owed-<thread>` (shot each).
   - Expected: the question card (api.md:1404-1487) and its form card (app.md:328); the permission card (api.md:1425), "<Role> wants to run a command", its reason, the command in a code block, "Allow once" and "Deny". Drawing: `card-question-picked.txt`, `card-form.txt`, `card-permission.txt`.
4. On the six-line permission: the command shows four lines and "Show all" (api.md:1425, D-788-1); `tap show-all-<post>` (shot).
   - Expected: the whole command shows; Allow once and Deny stay under it.
5. Answer the question with its `pick-<id>-A` or `option-<id>-A` (shot).
   - Expected: it folds to one row: a tick, the question, the option and Show (app.md:329). Drawing: `card-question-folded.txt`.
6. `tap deny-<post>` on the short permission: a one-line note opens, which may be empty (api.md:1425).

## 6. Settings and its children

1. `size iphone`, `tap home-settings` (shot).
   - Expected: the groups and rows of api.md:1799-1812 (Settings), each row opening a screen of its own (api.md:1803). Drawing: `settings-phone.txt`.
2. A row below the fold is reached with `scroll-to <key>` (the list scrolls until the row is fully visible), then tapped by its key from `elements`. For each row, tap it, shot it, then `back`:
   - "Text size": the seven steps, the current one checked, a sample line (app.md:140-152; drawing `text-size-phone.txt`);
   - "Notifications" (app.md:267-280; `notifications-off-phone.txt`);
   - "Hidden channels" (api.md:1808);
   - "Your picture" (`picture-set-phone.txt`);
   - "Models", "Limits and timeouts": values edited with their own control, never a free text field (api.md:1816-1818; `section-models-phone.txt`, `section-limits-phone.txt`, `setting-phone.txt`);
   - "Files", "Roles" (`section-files-phone.txt`, `section-roles-phone.txt`);
   - "Answers recorded for you": the confirm card (app.md:332; `section-answers-phone.txt`);
   - "Backups" (`section-backups-phone.txt`);
   - "Restart a role", "Stop a lane", "Restart the workers": each a sheet, the last two red (api.md:1811; `stop-lane-phone.txt`). Close each sheet with `back`, which dismisses an open sheet, without confirming.
3. The foot: `scroll-to` its last element, then read the version, `yardd` and the address, and "Change address" (app.md:198; api.md:1812).
4. `size mac`, Settings from the left column's gear (shot): a card from 900 points (app.md:128). Drawing: `settings-mac.txt`.

## 7. Mac panes

1. `store work qa-panes`, `store thread qa-panes Pane thread`, `frames 620`, `size mac` (shot).
   - Expected: the left column, then content panes as cards with 8-point gaps (app.md:126-128). Drawing: `home-mac.txt`, `channel-1200.txt`.
2. `tap channel-qa-panes`, `tap entry-<id>` (shot).
   - Expected: at 1100 points the thread sits beside its channel when the left column plus 320 plus 460 plus 16 fits, else covers it (app.md:127; api.md:1262, The thread beside its channel). Drawing: `thread-1000.txt`, `thread-1200.txt`.
3. `back`: Escape closes the thread first.
4. A place keeps its thread (app.md:131-133): open the thread, tap Inbox, tap the channel again: the thread is closed (app.md:132). Open it, open Settings and leave it: the thread stays (app.md:133).
5. Each pane once: Inbox, Tickets, System, Reports, Settings, each as a card (app.md:128; app.md:408-426, Tickets and Reports). Drawing: `tickets-wide.txt`, `system-1200.txt`, `reports-wide.txt`.
6. `size ipad`: a window narrower than 900 points, so the panes are not cards (app.md:128). Drawing: `pane-899-channel.txt`, `pane-899-thread.txt`.

## 8. A narrow iPhone

1. `size narrow` (320 by 568, the narrowest iPhone the app lays out for; `app/src/ui/cards.rs`, D-788-10) (shot).
   - Expected: the bar, Home and its rows fit the width; nothing runs past a side; labels truncate or wrap as at 390 (app.md:153-159, Accessibility).
2. Walk flows 3 to 6 at this size: in each, send `size narrow` where the flow says `size iphone` (it starts the app again on Home, so flow 3 first opens a channel and a thread as flow 2's steps 1 and 2 do), and take a shot at each screen.
   - Expected: the permission card shows four command lines with Allow once and Deny on the first screen (`app/src/ui/cards.rs`, D-788-1); the box takes the whole width (app.md:347-360); the thread's top keeps Back and ⋯ reachable (api.md:1292).
3. `type reply-box` with a long line of text: the focused box grows up to 40% of the screen's height (app.md:354).
