-- t-1156 (D-1156-2): `yard topic pass` is an alias of `yard activation end
-- --settled`, so a pass is a declaration. A pass already recorded becomes
-- the settled declaration it stands for, `pass_post` stays as the post it
-- was on, and `pass_why` goes: the line is `declared_why`.
UPDATE activations
   SET declared = 'settled', declared_on = NULL, declared_why = pass_why,
       declared_at = COALESCE(ended_at, started_at, queued_at)
 WHERE pass_post IS NOT NULL AND declared IS NULL;
ALTER TABLE activations DROP COLUMN pass_why;
