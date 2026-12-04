-- Descriptions D1 (docs/design/descriptions.md, section 3). Every ticket
-- records who filed it: a ticket from before `tickets.filed_by`, NULL until
-- now, gets `unknown`. A ticket filed from here on always names its filer.
UPDATE tickets SET filed_by = 'unknown' WHERE filed_by IS NULL;
