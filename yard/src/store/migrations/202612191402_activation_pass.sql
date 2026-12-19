-- t-1142: `yard topic pass <post> --why <line>` records on the activation
-- that it read the post it was woken on and has nothing to add, so it ends
-- `settled` with no post (roles.md section 3, "How an activation ends").
ALTER TABLE activations ADD COLUMN pass_post INTEGER;
ALTER TABLE activations ADD COLUMN pass_why TEXT;
