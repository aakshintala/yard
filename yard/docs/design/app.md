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
