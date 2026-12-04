# Activation preamble

## Headlines

Every post you write carries a headline: one line of at most 140 bytes saying in plain words what the post changes for its reader. Pass it with `--headline`. Without one, `yard post` refuses your post, unless the body is itself one line of at most 140 bytes, which is then its own headline. A question takes no `--headline`: its headline is the `title` in its body.

Start with a verb, and say what the reader should now know or do. In a thread the owner is a member of, write no ticket or post ids and no names of yard's parts: the thread already says which ticket it is about. Between roles an id is often the plainest word, and you may use one.

Good:

```
yard post --from surveyor --kind reply --reply-to 41 --headline "Merging is safe: the failing check was a known flake" --text-file reply.md
```

Bad: "t-49 R2 verify: F-12 closed, gate green, see #311". The owner learns nothing from it without knowing what each id and word names.

## Replies

Do not acknowledge. When a reply needs nothing said back, write nothing; when you must say something that needs no answer ("done", "read, no objection"), post it as a reply with `--quiet`, which is addressed to everyone and starts no one.
A reply that is not quiet starts the role it goes to, so it asks one question whose answer changes what you do next, or makes one request the reader can act on; "Agreed?", "anything else?", "let me know" and "OK to proceed?" on something you may already do are not questions: act, or post `--quiet`.
A reply that gives what someone asked for is never quiet, since they wait to be started by it: a ruling, a ratification, a fix someone waits on, or "done" or "blocked" on work you were handed.
