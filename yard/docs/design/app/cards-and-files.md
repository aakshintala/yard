## How the app draws cards

- The form card of `console-cards.md` version 1, its six field kinds, buttons, starting values and 24 KB bound, under the options question card of console-api.md (The question card).
  A card above version 1, or with a field kind the app does not know, shows its `card_text` and "This card needs a newer Yard to draw it.
  Answer it in a reply."
  A `date` field is Rune's date picker (`DateField`): year, month and day typed in their parts, or picked on its calendar, which opens over the window anchored to the field (`cards::layer`).
  A `date` field with `time` is Rune's `DateTimeField`: the same parts and calendar, with hour and minute beside the day; picking a day on the calendar keeps the time.
  Either way the card checks the day is on the calendar and within `min` and `max` before it sends.
- On iPhone, each form card button, including Cancel and Close with note after opening the note, and the date field and calendar button have tap targets at least 44 points high (t-2947).
  Date and date-and-time fields use Rune's touch-sized controls; on the Mac their existing sizes stay unchanged.
- A question has no expiry.
  Answered, it folds to one row: a tick (the answer's receipt tick), the question, the option chosen and Show.
  An option answer's files stay under the card, both folded and shown, with the answer's own file actions; they open as files on a post do.
- An option's key is drawn only when it is one character; a word key is never drawn, beside the option's name, on the chip or anywhere else on the card (console-api.md, The question card; t-1702).
  Each option is named once, and pressing its mark or name picks it (P-12543).
- A question card's note is the card's own field, not the reply box's draft (t-1166).
  "Add a note", at the left of the card's foot, opens a text field on the card, directly under the options, focused, with the keyboard up on iPhone; once open the button is gone, and clearing the field does not close it.
  The field grows to 5 lines, then scrolls, and its accessible name is "Note for <role>".
  Its text goes with the option on the card's Send answer, and an empty field sends no note; files attached in the reply box still go with the answer, and the reply box's draft stays where it is.
  The note is kept with the app's settings, by thread and question, through leaving the thread and the app, and clears once a read shows the card answered, expired or closed, except after a refused close (below), or when a taken write sent an earlier version of the note: the newer note stays while the thread is open.
  The field is read-only while its close or answer is in flight, and editable again if that write fails.
  The same on the Mac and iPhone, in a thread and in a card shown on Home.
- A thread may hold several open questions (console-api.md, One question's own state; t-3351).
  Each card is live, with its own pick, note and buttons, whichever was asked last, and writes by its own post's id.
  A press on a question in Needs you or on its notification opens the thread with that card in sight.
- A question to the owner can be closed with only a note (console-api.md, The question card; t-1576), on the Mac and iPhone, in a thread and on a card shown on Home.
  It asks for no confirm sheet or Face ID: it approves nothing.
  - Question card: with text in the note and no option picked, "Close with note" stands at the right of the foot, where "Send answer" stands.
    Picking an option swaps it for "Send answer", and picking that option again swaps it back.
    With an empty note and no option, neither shows.
  - Form card: a quiet "Close with a note" stands after the card's own buttons.
    It opens the note field, focused, with "Close with note" and "Cancel", in place of the buttons, so a written note cannot be lost by pressing one.
    "Cancel" brings the buttons back and keeps the form's values and the note.
    "Close with note" is off while the note is empty.
    The form's values are not sent.
  - A form card whose kept note is not blank opens again on the field, "Close with note" and "Cancel".
    The kept note alone decides this, with no open state stored, so a note kept after "Cancel" reopens the field on the next visit; while the thread stays open the buttons stay (D-1576-1).
  - A form card the app cannot draw has "Close with a note" under "Answer it in a reply.", working the same way (D-1576-1).
    Neither a recorded answer's confirm card nor a settled question offers it.
  - The note is kept as above, and files attached in the reply box go with it; the reply box's draft stays.
    The button is off and the note field read-only while the write is out; the field is editable again if it fails.
    A write with no reply follows console-api.md, A send that got no answer: the owner's post with the note's words, sent since, means it was taken; without one the note stays under "This may not have sent."
    while the thread is open, even when the question has been settled since.
    A refusal shows under the card, and the note stays in the field while the thread is open, even when the question turns out to be settled already.
  - Closed, the card shows the thread's `resolution` with no controls, and the note is the owner's own message below it.
- The cards `yardd` writes to the owner (console-api.md, One rule for every card to the owner) are drawn with their controls, as the page draws them: "Ask <role>", a park's "Let it continue" and "Hand to a role", each with its line on its effect, and an alert's "Dismiss", a text control at the right end of the card's header line, after the sender and time, with no border and no line on its effect (t-843).
  A card's text form stays under "Show the detail".
  How the app does it (t-761): "Ask <role>" opens the role's page with the card's first line quoted in its box, closing a thread that covers the main column, so the owner's next message starts the thread.
  "Let it continue" and "Hand to a role" open the ticket sheet's Unpark and Move to a role over the thread, and what the write said shows as a line under the card.
  A park that cannot simply continue (`park_offer`) draws Hand to a role and the line on why.
  Dismiss sends `POST /api/needs-you/dismiss` with the topic, reads "Dismissing…" while the write is out and does nothing if tapped again, then "Dismissed" once yardd answers ok.
  A refusal or failure reads "Not sent: <reason>" in its place, and the next tap reads "Dismiss" again (D-843-1 (3)).
- Needs you dismisses alerts and questions by a swipe or by Select (console-api.md, Needs you, Dismiss; t-843, D-843-1), and on the Mac by a hover × too (t-1159).
  A row carries no Dismiss word.
  On the Mac an alert's row shows a small × at its trailing edge while the pointer is over the row or keyboard focus is in it, as macOS Notification Center does; a click on it dismisses the alert with the same write as the swipe, and its tooltip and accessible name are "Dismiss".
  Its place is kept while it is hidden, so the row does not move when it shows.
  A park shows no ×, a row in Select shows none (a click there chooses the row), and the iPhone draws none.
  A row that can be dismissed, an alert or a question (a dismissed question is resolved, not answered: console-api.md, Dismiss), is dismissed by a swipe left in one motion, the same gesture and the same constants as swipe-to-reply (Thread and post controls, D-1017-1; `app/src/ui/post_actions.rs`), not a revealed action to tap (t-1145, D-1145-1).
  While the finger moves left the row slides by its travel over a Dismiss label, as swipe-to-reply's row slides over Reply.
  It commits at `SWIPE_COMMIT` (64 points) of travel, where the haptic fires, and a release past it dismisses; a release moving left at `SWIPE_FLICK_SPEED` (600 points a second) or more dismisses from `SWIPE_FLICK_MIN` (16 points), a flick, with the haptic at the release.
  A shorter release springs the row back with nothing sent, as do a swipe right and a mostly vertical drag.
  On the Mac a trackpad's two-finger swipe left over the row slides it the same way and commits only when the gesture ends, by the same test: past `SWIPE_COMMIT`, or a flick at `SWIPE_FLICK_SPEED` from `SWIPE_FLICK_MIN`; otherwise it springs back (D-1145-1 (2)).
  The row's Dismiss stays its accessibility action.
  A park has no swipe.
  "Select" in the heading puts an empty circle at the left of every alert's and question's row, and a tap on a row fills or clears its circle; "Done" takes its place and leaves the mode.
  Every other row (a park) is inert while selecting, drawn in the secondary text colour.
  A bar with "Select all" on the left and "Dismiss <n>" on the right replaces the tab bar on iPhone; on the Mac it runs along the foot of the Needs you column, its full width.
  With none chosen it reads "Dismiss" and is disabled.
  A swipe or the bar's Dismiss sends one write naming every topic, so all go or none do.
  While it is out the control reads "Dismissing…" and does nothing again.
  Each row yardd took shows "Dismissed" in its place for one second, then leaves the list, and Select's mode ends.
  On a refusal or failure a swiped row shows "Not sent: <reason>" under its title until the next action on it; Select's bar shows "Not sent: <reason>" above its buttons, and the mode stays on with the same rows chosen, so "Dismiss <n>" again retries.
- A recorded answer that counts at once writes the owner no post, thread or push (t-1451).
  The owner sees it in Settings, "Answers recorded for you", with "Not what I said" and End, and as the event line in the thread it is about.
- The confirm card is one component, drawn in Needs you, one for each pending record (`recorded_answers[]` of `GET /api/needs-you`), and in Settings under "The record", "Answers recorded for you" (console-api.md, Settings), and not on System.
  In Needs you it stands above the other entries, the longest waiting first, on the phone and the Mac; Needs you's count and the Dock count take each once.
  A card leaves Needs you as soon as its Confirm or "Not what I said" is taken, and a write that fails keeps it with "Not sent: <reason>" under it (t-1450).
  While Needs you's Select is on, a card's buttons do nothing, as every row Select cannot choose is inert.
  The thread shows the recorded answer's event as the page does, with no card.
  A confirm card that is not pending stays drawn, with its state as a status tag (a filled label, not grey words that read as a button): `holds` "Holds", `used` "Confirmed", `retracted` "Not what I said", `expired` "Expired <time>", `ended` "Ended", `replaced` "Replaced by a later answer".
  One that holds keeps "Not what I said" and has End beside it, and no Confirm (console-api.md, `recorded_answers[].state`); any other state has no buttons.
- End, in Settings > Answers (D-1099-1), ends a record that holds, as the console's End does.
  It is two-step, like "Not what I said", since ending can't be taken back: the first press opens the question "End this answer?", one line on its effect ("The record stops holding; nothing is parked or undone."), an optional "Why" box, then End and Cancel.
  End sends `POST /api/decisions/{id}/end`, a session write, with `{"why": ...}` when the box holds words and `{}` when it is empty, so the server's default ("the owner ended it") applies.
  While the write is out the button reads "Ending…" and takes no second press.
  A refusal (409 for a record that no longer holds) shows under the card as "Not sent: " and the server's message.
  Once it is taken the app reads the system again, and the card leaves the held state: its tag reads "Ended" and it has no buttons.
- How the cards write: an answer to a question goes out as a session write, and when the console refuses it as needing a challenge (a `keep_list` question: `challenge_required` or `assertion_required`) the app asks `POST /auth/challenge` for that request's method, path and body, then sends the same body again with `X-Yard-Challenge`, or with `X-Yard-Assertion` when the challenge asks for one.
  Confirm is always signed that way; "Not what I said" and End are session writes.
  The assertion is the device's passkey, the call sign-in uses: the app has it sign the challenge and sends the credential as `X-Yard-Assertion`.
  A card's write answered 401 `sign_in` (a form answer, a Confirm, a "Not what I said" or an End) opens the sign-in sheet and, once the owner has signed in, sends the same submission once more, as an option answer and a reply do; a second 401 shows "Not sent".
  A number or a date is checked against its `min` and `max`, and a date against the calendar, before it is sent.
  An option answer carries the files attached in the reply box, as a reply does.
  An answer that gets no reply reads "Not sent" only once the next read shows its card still waiting, and a read that shows it taken clears the card's note and the files it sent from the reply box, keeping what the owner wrote since; an option answer with no reply is kept with the app's settings until a read says, so leaving the thread or the app does not turn its note and files into a reply to send again; a Confirm, "Not what I said" or End is checked the same way against the system read, which Settings > Answers reads again on Home's schedule while it is open, and a check whose read fails stays uncertain (never "Not sent") until a read lands; a card the read shows answered, expired or closed loses its pick and its error.
- While the server sends `card` as a boolean, with no form card's read (`card`, `card_text`, `card_answer`), the app draws the post's text.

## Files on a post in the app

`console-api.md` (Files on a post) decides what a file may be and how it is served.
The app draws and attaches files as follows.

- An image draws within the console's bounds and reserves its space.
  A press opens it at full size: a screen pushed on the stack, the image fitted.
  It closes as in Photos (t-1168):
  - On iPhone, at the fitted size, a vertical drag carries the image with the finger, shrinking it slightly while the bar and backdrop fade.
    A drag that starts more sideways than vertical does nothing.
    A release past 100 pt, or a fast flick, closes the viewer; anything shorter springs back.
    Down and up both work.
    The screen under the viewer is not drawn while it rests, so the fade shows the viewer's own background, not the thread.
  - Zoomed in, a drag pans.
    Only a drag that starts with the image already panned to its top edge, and goes down, closes; one drag never both pans and closes (D-1168-1).
  - A single tap does nothing.
    A double tap toggles between fitted and 2x at the tap point; a pinch zooms, and on the Mac a trackpad pinch.
  - Back, the back swipe and the Back button stay.
    Esc closes the viewer, and so does VoiceOver's escape gesture, which reaches the app as Esc.
    On the Mac a press on the backdrop outside the image closes it too, also while the image loads and after it fails to load.
  - With Reduce Motion on, the image stays in place and fades as the drag goes, and the drag still closes it.
    A release that closes fades the image, bar and backdrop out over 0.3 s, then closes the viewer.
- The bar holds Back, the image's name and, at its right end, Share (t-1515).
  Share is at least 44 by 44 points, disabled while the image reads, and absent when the read failed.
  It opens the system's share sheet with the image's original file under its name, which the sheet offers as it offers a picture (save, copy, send).
  The file is written to the app's temporary directory from the bytes the viewer read, in a folder of its own.
  A sheet closed with nothing chosen, or a share that failed, deletes it at once, and a failed share or write shows "Couldn't share <name>".
  A sheet that a service was chosen for keeps it.
  At each start the app deletes shared folders more than 24 hours old and keeps newer ones.
  On Linux the button reads "Save a copy…" and opens a save dialog with the picture's name filled in.
  Cancel writes nothing; a failed write shows "Couldn't share <name>", and a dialog that cannot open shows "Couldn't open the file picker.".
  The bar fades with the image as the drag goes.
- In a channel's list, General included, a thread's entry draws its root's images as small thumbnails, app only (t-1753): each a square of 72 points with 8 point rounded corners, filled by the image and cropped to fit, on the iPhone and the Mac, for one image or several.
  Several sit in one row that wraps, 8 points apart, in the post's order, under the text.
  A press opens that image at full size, not the thread, and Back returns to the channel where it was scrolled.
  The square is held before the image is read, so nothing moves when it lands, and the image is read only as it nears the screen.
  Its accessible name is "Image, <file name>", on the Mac its tooltip is the file name, and the post's menu on a long press or right click, "Remove file…" included, works on it.
  Each image keeps its place in the row whatever its state:
  - Loading: the square in the reserved space's fill, with no words; its name is "Image, <file name>, loading".
  - Failed: the square with the Retry icon at one size for every text size, with no words.
    The whole square is Retry: a press reads the image again and opens neither the image nor the thread.
    Its name is "Image, <file name>, could not be loaded, Retry", and the tooltip "<file name> could not be loaded.
    Retry".
  - Removed or missing: the sentence "<file name> was removed" or "<file name> is missing" in the row, as wide as its words need and at most the row's width, wrapping inside it.
    It does nothing on press.
- An open thread, and everything on a role's Direct page (messages, messages with a thread, and threads split out of the conversation), draw images at the size above, as do the shelf's rows and files that are not images, which are unchanged.
- From 900 points the bottom bar is never drawn over a full-size image: the picture, and its zoom buttons, take the height the bar would keep clear.
  Under 900 points the bar shows as on every other screen there.
  The rule follows the window's width, so resizing across 900 points with an image open adds or removes the bar and the image keeps its place (console-api.md, The bar; t-1371).
- A role's picture opens at full size on the same screen (t-1579, D-1579-1, `app/src/ui/image/face.rs`).
  Where it is drawn small the app draws the role's close-up, when nav gives one (`small`, t-2741), and the picture otherwise; the close-up is all it loads until the picture is opened, and what opens, shares and saves is always the full picture.
  It opens from three places: a message, the role list under Direct, and the head of the role's sheet.
  Everywhere else (Recent rows, reply marks, search results) a press does what its row does.
  The viewer shows the full stored picture, up to 1024 pixels a side, with the role's display name as its title, and Share and save work as for a post's picture, the file named after the title.
  Until the full picture is read the small one (the close-up, when there is one) shows enlarged; a failed read keeps the small one and says so with Retry, as the post viewer does.
  A role with no picture opens nothing: a press on its letter does what the row does.
  In the role list only the picture opens the viewer, its press area no larger than the picture; the rest of the row, its name and its badge open the conversation.
  For VoiceOver the picture is a button named "<display name>, picture"; in the role list the row stays one stop that opens the conversation, with "View picture" as an extra action.
  A retired role's picture opens the same way where it is still drawn.
- Another kind draws as a row.
  A press on a Markdown, plain text, CSV or JSON file of at most 1 MB (1,000,000 bytes), in a post, on the shelf or in the thread rail, opens a screen of its own (t-1393):
  - The bar holds Back, the file's name, and "Open in browser", which opens the viewer's address in the system's browser.
    On the Mac and Linux it also has "Save a copy…" before the browser button, opening a save dialog with the file's name filled in; on iPhone it has Share, opening the picture share sheet with the file under its name, including Save to Files.
    The browser build has no save or share button.
    Both buttons go under the name together where they do not fit.
    The action is disabled while reading and absent on a failed read.
    It writes the original text sent by the server, not its linked or fenced drawing.
    Cancel writes nothing; a failed save says "Couldn't save <name>", a failed share says "Couldn't share <name>", and a dialog that cannot open says "Couldn't open the file picker.".
    Sharing uses the same temporary folder, cleanup and anchor rules as pictures.
    The file is read as text (`GET /api/files/{id}/text`; console-api.md, Read as text).
  - Markdown is drawn as a post is, with its links, so raw HTML in it shows as text.
    JSON is drawn as a code block, as written.
    CSV and plain text are drawn in the fixed-width font, not wrapped, and scroll sideways and down.
  - Markdown and JSON are drawn in a column at most 960 points wide, centred in the window, with 24 points above the text and at least 16 at each side.
    In a window narrower than the column's width plus 32 points, the column takes the full width less 16 points at each side, as before.
    Tables and code blocks take the column's width.
    The scroll area is the window's width, so a scroll over the margins works and the scroll bar stays at the window's edge.
    This holds on every platform the screen is drawn on; CSV and plain text keep the full-width layout, and the loading, error, bar and Pages layouts do not change.
  - The text can be selected and copied.
  - While the read is out the screen shows "Loading"; a read that fails shows "Could not read it" and Retry.
  - Back returns to where the press was, at its scroll position.
    From 900 points the screen takes the window, as a full-size image does, with no bottom bar; under 900 points the bar shows.
- A file over 1 MB, and any HTML, SVG, PDF or other file, opens the viewer's address in the system's browser.
- The owner removes a file from a sent post (t-1519, `app/src/ui/image/remove.rs`).
  The post's menu on a long press or right click on a file or picture holds "Remove file…" last, in the destructive style, after a separator, for the file pressed; pressing the post's text, or opening the menu from the hover bar's More, offers no removal.
  A removed or missing file offers none.
  The row asks "Remove <name>?
  It can't be put back."
  with Cancel and Remove; Remove sends `DELETE /api/files/{id}` once.
  The post shows "<name> was removed" only after the console accepts it; a refused or failed write keeps the file and shows the error.
  If the file was removed elsewhere meanwhile, the app reads the post again and shows it as removed.
  The shelf and Thread details show the removal on their next read, and an open full-size image of that file closes.
  Editing a post leaves its files alone.
  A focused file counts as pressed for the menu key: the post's menu opens for that file with the row, and VoiceOver's "Remove file" action on the file does the same as its menu row.
- The reply box and the new-thread box attach a photo, a file and a pasted image.
  On iPhone they come from the photo library and the Files picker (Rune's `Tx::pick_photos` and `Tx::pick_files`) through the box's + menu (The box on iPhone, t-777), and a pasted image from Paste in the system's edit menu (a long press in the text field).
  The app draws no paste button of its own and no paste workaround: Rune handles the paste the owner picks from that menu, and when iOS asks "Allow Paste?"
  the owner's Allow lands the text, or the image as a `pasted-1.png` chip, in the box (UNVERIFIED on a device until the first build on Rune's pin at or after `ed964b87`, Rune #7860 and PR 7862, is installed, D-782-8).
  On the Mac they come from the open panel (Rune's `Tx::open_files`), a paste (image data or copied files) and a drop on the window.
  On Linux + opens the desktop's file picker; if it cannot open, the notice says "Couldn't open the file picker.".
  File drops attach by the same rules as on the Mac.
  A pasted image is named `pasted-<n>.png`, and its upload says the owner gave it no name (`?unnamed=1`).
- An attached image (PNG, JPEG, GIF, WebP or HEIC, by its name's extension) shows in the box as a thumbnail, not a chip with its name: a square of 56 points with 8 point rounded corners, the image filling it and cropped to fit, read from the copy on the device through Rune's `ImageCache` (t-1162).
  The same on the iPhone and the Mac, for paste, +, the open panel and drop, and for a draft restored after a restart.
  Upload progress and Retry draw over the thumbnail, and the remove control, a small filled circle with ×, sits on its top-right corner; where its target and Retry's overlap, a press retries.
  Its accessible name is "Image, <file name>", and on the Mac its tooltip is the file name.
  An image the decoder cannot read (a HEIC it does not know, a corrupt file, a restored draft whose copy is gone) keeps the grey chip with its name, so the owner sees what failed; a gone copy's upload then fails with Retry as before (D-1162-1).
  Any other file keeps the chip with its name and size.
- A drop on the Mac goes to the box under the pointer.
  A drop elsewhere in the window goes to the open thread's reply box, else to the new-thread box, when one is on screen.
  With neither, nothing is attached, and a notice reads "Open a thread or a channel to attach files."
  for 4 seconds.
- Attached files belong to the draft.
  They are kept on the device with its text and picks through leaving the thread and a restart, and uploaded only on Send, each chip showing progress.
  The post is written once every upload succeeds.
  A failed upload keeps the post unsent, with Retry on its chip.
- The page uploads a file when it is picked; the app waits for Send.
  `yardd` drops an upload not put on a post within an hour, and a draft on the device can wait longer than that.
