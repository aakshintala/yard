-- Order O3 (docs/design/order.md, section 4). The mark that a ticket is the
-- fix for its repo's red main. `fixes_main_at` is when the mark was set, in
-- Unix ms, and NULL when the ticket is not marked; `fixes_main_by` and
-- `fixes_main_why` say who set it and why. Closing the ticket clears all three.
ALTER TABLE tickets ADD COLUMN fixes_main_by TEXT;
ALTER TABLE tickets ADD COLUMN fixes_main_why TEXT;
ALTER TABLE tickets ADD COLUMN fixes_main_at INTEGER;
