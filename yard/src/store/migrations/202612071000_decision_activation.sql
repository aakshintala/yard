-- The decision guard (`docs/design/roles.md`, section 5; ticket R7): the
-- activation whose token recorded a decision on a ticket (`yard answer`,
-- `yard settle`, a ruling), so a decision is refused only for one another
-- session recorded after the activation last read (D-172-1, 1). NULL for
-- every other writer and for decisions from before the column.
ALTER TABLE decisions ADD COLUMN activation INTEGER REFERENCES activations (id);
