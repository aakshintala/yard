# QA flows

The flows the daily QA run walks first (`brief.md`), in the driver's commands (`app/AGENTS.md`, QA driver). Each gives its steps and where the expected result is written: a section of `yard/docs/design/app.md` (`app.md, <section>`), of `yard/docs/design/console-api.md` (`console-api.md, <section>`), which app.md defers to for what a screen shows, and the kept drawing in `app/screens/` that shows it from fixtures. The docs say what the owner expects; this file adds no rule of its own.

A step written `tap "Text size"` taps the element whose `label` is that text: read its `rect` from `elements` and tap its centre with `tap <x> <y>`. Keys with an id, such as `entry-<id>`, take the id a `store` step answered. After each `store` step run `frames 620`, so Home's next read lands. Take a `shot` at each step marked (shot), and of anything that looks wrong.

## 1. Recent and its filters

1. `store work qa-recent`, `store thread qa-recent Recent thread` (answers the thread's `id`), `store note <id> A reply from flywheel` (a thread is unread only when someone else posted last), `store ask Pick a window`, `frames 620`.
2. `size iphone`, `tap bar-recent` (shot).
   - Expected: "Recent" opens on All, with pills All, Unread and Needs you; the bar's count is the Needs you count alone (console-api.md, Recent). Drawing: `recent-phone-light.txt`.
3. `tap recent-filter-unread` (shot), tap "Recent thread", then `back`.
   - Expected: Back returns to Unread; the opened thread has left it (console-api.md, Recent).
4. `tap recent-filter-needs` (shot).
   - Expected: what needs the owner, longest wait first, with Select (console-api.md, Recent; Needs you). Drawing: `recent-needs-phone-light.txt`, `needs-select.txt`.
5. `size mac`, then tap the left column's Recent (shot).
   - Expected: All, as a card from 900 points (app.md, On the Mac). Drawing: `recent-mac-light.txt`.
6. On a channel with an unread entry: the unread pill and Mark all read (console-api.md, A channel and a role's page).

## 2. A channel

1. `store work qa-channel`; three `store thread qa-channel <text>` with different texts; `frames 620`.
2. `size iphone`, `tap channel-qa-channel` (shot).
   - Expected: the channel's top, "# qa-channel" in a pill over "<n> threads, …" (console-api.md, A channel and a role's page); one entry per thread, oldest at the top, and it opens at the newest (console-api.md, A channel and a role's page). The box floats above the bar (app.md, The box on iPhone; console-api.md, The phone, under 900px). Drawing: `channel-phone.txt`, `shelf-390.txt`.
3. Long press is a device gesture; on the Mac a right click on a row opens its ⋯ (app.md, Thread and post controls). Check the ⋯ actions (app.md, Thread and post controls) from `thread-more` instead.
4. `type compose-text A new thread`, `tap compose-send`, then `frames 620` (shot).
   - Expected: the new thread is an entry in the channel (console-api.md, Where a new thread goes).

## 3. A thread

1. From flow 2, `swipe entry-<id> 100` to Reply (shot).
   - Expected: "Thread" with its place in a pill, Back and ⋯ (console-api.md, The phone, under 900px); posts, the rail and the reply box (console-api.md, The thread; The thread's rail). Drawing: `thread-390.txt`, `thread-rail-iphone.txt`.
2. `tap thread-more` (shot): Rename, Move and Unsubscribe as a sheet of rows (app.md, Thread and post controls; console-api.md, The thread's bar). `back`.
3. `store note <id> A reply from flywheel`, `frames 620`.
   - Expected: the reply shows in the open thread without reopening it.
4. `type reply-box Thanks`, `tap send` (shot).
   - Expected: the sent reply is drawn as app.md, A reply that is sent, says, with the marks it had in the box (app.md, The box on the Mac).
5. `back`, `back`: the channel, then Home (console-api.md, The phone, under 900px).

## 4. DM swipe-reply

1. `store dm A message to the owner`, `frames 620`.
2. `size iphone`, `tap role-flywheel` (shot).
   - Expected: the role's page is one conversation (app.md, Direct). Drawing: `direct-phone.txt`.
3. `swipe entry-<id> 40`: under the commit distance, nothing opens (app.md, Thread and post controls); `elements` still lists `entry-<id>`.
4. `swipe entry-<id> 100` (shot).
   - Expected: a swipe right replies, commits past 64 points, and opens the message's thread with its reply box (app.md, Thread and post controls; Direct); no visible Reply control on iPhone (app.md, Thread and post controls). The thread is rooted at that message, not another (app.md, Direct; t-1017).
5. `type reply-box Got it`, `tap send`, `back` (shot). Drawing: `direct-sent-phone.txt`.
6. `tap channel-about` (shot), then `back`.
   - Expected: the pill with the role's name opens its sheet as a screen of its own, and `back` returns to the conversation where it was left (console-api.md, A role's sheet). Drawing: `sheet-phone.txt`.

## 5. Question cards

1. `store ask Which day?`, `store card Pick a window`, `frames 620`.
2. `size iphone`, `tap bar-recent`, `tap recent-filter-needs`; open each card's thread from its Needs you row, `tap unread-<thread>` while it is unread, else `tap owed-<thread>` (shot each).
   - Expected: the question card (console-api.md, The question card) and its form card (app.md, How the app draws cards). Drawing: `card-question-picked.txt`, `card-form.txt`.
3. Answer the question: `tap pick-<id>-A`, its option's mark and name, then `tap send-answer-<id>` (shot).
   - Expected: it folds to one row: a tick, the question, the option and Show (app.md, How the app draws cards). Drawing: `card-question-folded.txt`.

## 6. Settings and its children

1. `size iphone`, `tap home-settings` (shot).
   - Expected: the groups and rows of console-api.md, Settings, each row but Theme and Text size opening a screen of its own (console-api.md, Settings). Drawing: `settings-phone.txt`.
2. A row below the fold is reached with `scroll-to <key>` (the list scrolls until the row is fully visible), then tapped by its key from `elements`. For each row, tap it, shot it, then `back`:
   - "Text size" opens nothing: on its row, `tap text-size-larger`, `tap text-size-smaller`, then `tap text-size-value` for the default (app.md, Text size; no `back` for it);
   - "Notifications" (app.md, Notifications; `notifications-off-phone.txt`);
   - "Hidden channels" (console-api.md, Settings);
   - "Your picture" (`picture-set-phone.txt`);
   - "Models", "Limits and timeouts": values edited with their own control, never a free text field (console-api.md, Settings; `section-models-phone.txt`, `section-limits-phone.txt`, `setting-phone.txt`);
   - "Files" (`section-files-phone.txt`);
   - "Answers recorded for you": the confirm card (app.md, How the app draws cards; `section-answers-phone.txt`);
   - "Backups" (`section-backups-phone.txt`);
   - "Restart a role", "Stop a lane", "Restart the workers": each a sheet, the last two red (console-api.md, Settings; `stop-lane-phone.txt`). Close each sheet with `back`, which dismisses an open sheet, without confirming.
3. The foot: `scroll-to` its last element, then read the version, `yardd` and the address, and "Change address" (app.md, Setting up the address; console-api.md, Settings).
4. `size mac`, Settings from the left column's gear (shot): a card from 900 points (app.md, On the Mac). Drawing: `settings-mac.txt`.

## 7. Mac panes

1. `store work qa-panes`, `store thread qa-panes Pane thread`, `frames 620`, `size mac` (shot).
   - Expected: the left column, then content panes as cards with 8-point gaps (app.md, On the Mac). Drawing: `home-mac.txt`, `channel-1200.txt`.
2. `tap channel-qa-panes`, then `swipe entry-<id> 100` to Reply (shot).
   - Expected: at 1100 points the thread sits beside its channel when the left column plus 320 plus 460 plus 16 fits, else covers it (app.md, On the Mac; console-api.md, The thread beside its channel, from 900px). Drawing: `thread-1000.txt`, `thread-1200.txt`.
3. `back`: Escape closes the thread first.
4. A place keeps its thread (app.md, On the Mac): open the thread, tap Recent: the thread closes. Tap the channel again: the thread is open again, scrolled where it was (app.md, On the Mac). Open it, open Settings and leave it: the thread stays (app.md, On the Mac).
5. Each pane once: Recent, Tickets, System, Reports, Settings, each as a card (app.md, On the Mac; Tickets in the app; Reports in the app). Drawing: `tickets-wide.txt`, `system-1200.txt`, `reports-wide.txt`.
6. `size ipad`: the iPad is drawn as a real iPad is, its device the iOS one (`device.phone` true) at 834 by 1194 points, so it is laid out as on iPhone and answers touch; the panes are not cards (app.md, On the Mac). The Mac under 900 points is not reachable here (`size mac` is 1100 points); its drawings are `pane-899-channel.txt` and `pane-899-thread.txt`, which the tests in `src/ui/card_tests.rs` compare.

## 8. A narrow iPhone

1. `size narrow` (320 by 568, the narrowest iPhone the app lays out for; `app/src/ui/cards.rs`, D-788-10) (shot).
   - Expected: the bar, Home and its rows fit the width; nothing runs past a side; labels truncate or wrap as at 390 (app.md, Accessibility).
2. Walk flows 3 to 6 at this size: in each, send `size narrow` where the flow says `size iphone` (it starts the app again on Home, so flow 3 first opens a channel and a thread as flow 2's steps 1 and 2 do), and take a shot at each screen.
   - Expected: the box takes the whole width (app.md, The box on iPhone); the thread's top keeps Back and ⋯ reachable (console-api.md, The phone, under 900px).
3. `type reply-box` with a long line of text: the focused box grows up to 40% of the screen's height (app.md, The box on iPhone).
