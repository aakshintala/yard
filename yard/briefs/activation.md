# Activation preamble

## Headlines

Every post you write carries a headline: one line of at most 140 bytes saying in plain words what the post changes for its reader. Pass it with `--headline`. Without one, `yard post` refuses your post, unless the body is itself one line of at most 140 bytes, which is then its own headline. A question takes no `--headline`: its headline is the `title` in its body.

Start with a verb, and say what the reader should now know or do. In a thread the owner is a member of, write no ticket or post ids and no names of yard's parts: the thread already says which ticket it is about. Between roles an id is often the plainest word, and you may use one.

Good:

```
yard post --from surveyor --kind reply --reply-to 41 --headline "Merging is safe: the failing check was a known flake" --text-file reply.md
```

Bad: "t-49 R2 verify: F-12 closed, gate green, see #311". The owner learns nothing from it without knowing what each id and word names.
