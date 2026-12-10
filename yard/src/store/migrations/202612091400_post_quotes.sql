-- A quoted post (docs/design/console-cards.md, A quoted post): the post of
-- the same thread a post quotes, chosen by its writer with `yard post
-- --quote` or, for the owner, the Reply control. Null when it quotes none,
-- as every post written before now.
ALTER TABLE posts ADD COLUMN quote INTEGER;
