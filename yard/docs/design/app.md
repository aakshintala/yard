<!-- Index made by yard/scripts/split_docs.py. A branch that conflicts here runs `python3 yard/scripts/split_docs.py carry`. -->

# The Yard app: Mac, iPhone and planned Linux desktop

The Linux desktop app is planned again since 2026-12-30.
The app builds for Mac and iPhone; the console retains its independent browser pages.
What is built stays true.

`console-api.md` is the console's contract and stands.
This page adds a client of it: a native app for the Mac and the iPhone, with a Linux desktop app planned, in one Rust codebase.
The page in the browser takes no new work and is deleted once the app covers it, except three break-glass pages (console-api.md, The page's end).

- [app/toolkit.md](app/toolkit.md): Decisions · What is fixed and what is not · The toolkit
- [app/threads.md](app/threads.md): How a channel draws its list · Thread and post controls · Editing a post · Links in a post · A stand-up · Dialog surfaces · Glyphs and words on buttons
- [app/platforms.md](app/platforms.md): On the Mac · Theme · Text size · Tables · Code blocks · Accessibility · Where the code lives · How it is checked · Platforms · Linux desktop · Android and Windows · Budget

## Daily speed figures

The app times its own ordinary use on the Mac and the iPhone, sums up each day and sends the finished days to the signed-in console.
The owner does nothing and sees nothing: no screen, line or setting mentions it.
The wire form is [console-api/writes.md](console-api/writes.md), Daily app speed summaries; what the service does with a figure is `yard/docs/contracts.md`, Daily speed figures.

What is timed:

- `start_ms` is from the start of the process to the first frame drawn, and `content_ms` from the same start to the first drawn frame whose screen shows what was read for it.
- `home_ms`, `channel_ms`, `thread_ms`, `direct_ms` and `system_ms` are each opening of that screen, from the start of the first frame that shows it to the first drawn frame with its read shown; coming back to a screen counts as an opening.
- `app.scroll.frames` counts the intervals between drawn frames in which the list of Home, a channel, a Direct page or a thread moved, and `app.scroll.over_16_7` those longer than 16.7 ms.
  A gap over 250 ms is a finger held still, not a slow frame.
- Frame callbacks measure submission, not screen scanout: the app has drawn the frame and handed it to the system, and the display shows it a little later.
- A 60 Hz display draws every 16.7 ms, so small jitter puts ordinary frames over the line; compare the share between days, and do not read it as frames lost.

What is left out:

- A start or opening that the app goes off screen during, that waits on sign-in or the address field, or that takes over 60 seconds.
- The start when iOS launched the process ahead of the owner opening the app.
- Measuring runs (`--measure-app`, `--measure-state`), a run on a copy (`--data-dir`) and debug builds, so automated navigation never counts.
- What Apple's MetricKit reports: that is a later ticket.

A summary holds the day, `mac` or `iphone` (an iPad counts as `iphone`), the app and system versions and the fixed figure names with their numbers.
It holds no text, title, id, address or device name.
The day is the device's own calendar day, and the versions are those the day was last measured on, not those of the day it is sent.

What waits on the device:

- The figures are in the app's settings file, saved when the app is hidden, loses focus, closes or quits; a crash loses what came after the last save.
- At most 14 days are kept, today included, and the oldest goes first.
- At most 128 samples of each timing are kept a day; past that every second one is dropped, evenly, and the count and the slowest still cover every reading.

Sending:

- Only a day that is over is sent, because a second send replaces the whole day.
- Once the service has taken a day, nothing more is recorded for it or an earlier one, so a clock or time zone moved back cannot replace a whole day with part of one.
- A send is tried when the app comes to the front, when sign-in completes or is restored, and in Home's existing read for a Mac left open past midnight; it adds no timer and no background wake-up.
- It runs off the UI thread, one at a time, and at most once an hour in a session for the same day and sign-in.
- A day leaves the device only on a 2xx answer.
  A 400 for a day still ahead in the owner's time zone, a 404 from an older service, any other refusal and no answer all keep it for a later try, and show nothing.

What it costs, measured on a Mac with a release build and no window:

- About 0.1 microseconds a drawn frame, and about 0.2 while a list scrolls, of the 16.7 ms a frame has.
- About 5 KB saved for a day with 30 readings of each timing, and at most about 165 KB for 14 full days.
- About 5 to 9 ms for a save, which writes the settings file on the UI thread as the app leaves the front, and only when there is something new.
- One request of about 1.7 KB for each finished day.
- UNVERIFIED on an iPhone: its cost there, and that its frame callback arrives as the Mac's does.

## Stopping things

On Restart a role and Stop a lane, Confirm with no selection says "Pick one first" and sends nothing.
Choosing a role or ticket clears that message, but leaves a sent action's result or refusal in place.

## Setting up the address

At first launch the app shows one field: the console's address.

- A bare host is read as `https://`, and only the origin is kept.
- An address the field cannot use stays in the field with one line: "Type the console's address" when it is empty, "The address must start with https" for `http://` or any other scheme, and "That is not an address" when no host is left.
- The address is kept once `GET <origin>/api/nav` answers 200 with the nav read within 10 seconds.
  Otherwise the field stays, with "Could not reach Yard at <origin>" or "That address did not answer as Yard".
- When the address passes but cannot be saved, the field stays with "Could not save the address", and the address kept before, if any, is kept.
- When a write to the app's settings fails (a full or read-only disk), a send still goes out and its read-back still works for this run: what the settings keep is held in memory until the app quits.
  A thread's reply box shows one line above it, "Could not save to this device: drafts are not kept if the app quits.", until a write succeeds (D-605-1).
- The typed address: the field shows these lines and no others: "Type the console's address", "The address must start with https", "That is not an address", "Could not reach Yard at <origin>", "That address did not answer as Yard" and "Could not save the address".
- On a later launch Home opens at once.
  When its read fails it shows "Try again" and "Change address".
  A kept address is replaced only by one that passes.
  "Change address" is also at the foot of Settings.

- [app/sign-in.md](app/sign-in.md): Writes during an update · Sign-in · What each device does · The sign-in sheet · When the console moved · Enrol with a code · Add a device · On Linux · Install
- [app/notifications.md](app/notifications.md): Notifications · Turning them on · Encrypted notifications
- [app/direct-and-recovery.md](app/direct-and-recovery.md): Server · Direct · A role's state under Direct · Recent rows · The ticket a thread is about · A reply that is sent · How the app last ended
- [app/cards-and-files.md](app/cards-and-files.md): How the app draws cards · Files on a post in the app
- [app/composer.md](app/composer.md): The box on iPhone · The box on the Mac · The model and effort picker · A post's header · Role machines
- [app/tickets-and-reports.md](app/tickets-and-reports.md): Role names · Search in the app · Tickets in the app · The last good read · When Home shows Down · Reports in the app · The page in the app · New channel · A channel's Settings
