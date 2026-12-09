-- A card on a question to the owner, and the owner's answer to it as data
-- (docs/design/console-cards.md). `card` is the card as the role wrote it
-- with `v`, `card_text` its text form, derived when the post is written;
-- `card_answer` is on an `answer` the owner gave by pressing a card's
-- button. NULL on every other post.
ALTER TABLE posts ADD COLUMN card TEXT;
ALTER TABLE posts ADD COLUMN card_text TEXT;
ALTER TABLE posts ADD COLUMN card_answer TEXT;
