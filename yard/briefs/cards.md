# Worked cards

Three cards a role posts with a question to the owner. Each passes `yard card check`. Add `--reply-to <id> --seen <id>` to ask in the thread the question is about. The question's title, context, options argued and recommendation go in its JSON, as the preamble says; the card holds only what the owner fills in and the buttons that answer. Write both files under `$TMPDIR`, never `/tmp`, and join each write, the check and the post with `&&`, so a failed one stops the post.

```
yard card check "$TMPDIR/card.json" &&
yard post --from switchyard --to owner --kind question --text-file "$TMPDIR/question.json" --card "$TMPDIR/card.json"
```

A field is `note`, `text`, `number`, `date`, `check` or `pick`. Every field but a `note` has a `key` (lowercase letters, digits, `_`) and a `label`, and a starting value in `values`. Each button has an `id`, a `label` and `says`: the sentence recorded as the owner's answer, so it says what pressing does. At most one button is `"primary": true`.

## A pick with a note

The question: which repo moves onto yard next. The owner picks one and says what the move must not break.

```json
{
  "fields": [
    {"key": "repo", "type": "pick", "label": "Repo to move next",
     "options": [{"label": "The app", "value": "app"}, {"label": "The docs site", "value": "docs"}, {"label": "The bench", "value": "bench"}]},
    {"key": "keep", "type": "text", "label": "What the move must not break", "lines": "many"}
  ],
  "buttons": [
    {"id": "move", "label": "Move it", "says": "Move the chosen repo onto yard next", "primary": true},
    {"id": "wait", "label": "Not yet", "says": "Move no repo onto yard this week"}
  ],
  "values": {"repo": "docs", "keep": ""}
}
```

The answer's `card_answer` names `move` or `wait`. With `move`, `values.repo` is the repo; `changed` says whether the owner chose it or left the recommended one.

## Several values

The question: the box's lane limits. The owner sets how many lanes run, whether the nightly bench runs, and which model families may build.

```json
{
  "fields": [
    {"key": "lanes", "type": "number", "label": "Lanes at once", "min": 1, "max": 8, "step": 1},
    {"key": "bench", "type": "check", "label": "Run the nightly bench"},
    {"key": "families", "type": "pick", "label": "Model families that may build", "many": true,
     "options": [{"label": "Family A", "value": "family-a"}, {"label": "Family B", "value": "family-b"}]},
    {"key": "note", "type": "text", "label": "Anything else"}
  ],
  "buttons": [
    {"id": "apply", "label": "Apply", "says": "Apply these lane limits on the box", "primary": true},
    {"id": "keep", "label": "Keep as is", "says": "Keep the box's lane limits as they are"}
  ],
  "values": {"lanes": 4, "bench": true, "families": ["family-a", "family-b"], "note": ""}
}
```

## A date with a number

The question: raise the daily spend cap until a release ships. The owner sets the cap and the day it falls back.

```json
{
  "fields": [
    {"type": "note", "text": "The cap falls back to its configured value at the start of the day after the date."},
    {"key": "cap", "type": "number", "label": "Daily cap in dollars", "min": 0, "max": 200, "step": 5},
    {"key": "until", "type": "date", "label": "Raised until", "min": "2026-12-15", "max": "2027-01-31"}
  ],
  "buttons": [
    {"id": "raise", "label": "Raise it", "says": "Raise the daily spend cap until the date set", "primary": true},
    {"id": "hold", "label": "Keep the cap", "says": "Keep the daily spend cap as it is"}
  ],
  "values": {"cap": 60, "until": "2026-12-22"}
}
```
