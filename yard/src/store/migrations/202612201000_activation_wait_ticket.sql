-- t-1174: `yard activation end --waiting-on <ticket> --why <line>` records
-- on a park activation that the park stays parked until that ticket merges
-- or closes, so a clean exit ends it `waiting` and the ticket's merge or
-- close wakes the role on the park again (roles.md section 3, "How an
-- activation ends"; D-1174-1).
ALTER TABLE activations ADD COLUMN wait_ticket INTEGER;
ALTER TABLE activations ADD COLUMN wait_why TEXT;
CREATE INDEX activations_wait_ticket ON activations (wait_ticket) WHERE wait_ticket IS NOT NULL;
