-- Why each holder of a `quota:<step>` condition waits, as a JSON list of
-- the providers out for it and the families that wrote its change
-- (`docs/design/models.md`, section 4): the condition's alert names the
-- reasons of the holders it counts, so one that stops waiting takes its own
-- away. Null for a holder of any other condition.
ALTER TABLE condition_holders ADD COLUMN reasons TEXT;
