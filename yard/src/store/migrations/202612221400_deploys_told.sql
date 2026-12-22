-- `told_at` is when yardd told the chief that this unconfirmed deploy needs
-- them (docs/design/worker.md, section 9a): once a deploy, over restarts too.
ALTER TABLE deploys ADD COLUMN told_at INTEGER;
