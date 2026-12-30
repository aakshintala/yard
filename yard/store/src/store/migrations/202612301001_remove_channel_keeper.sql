-- A channel keeps its identity and all references; old work events remain history.
ALTER TABLE works DROP COLUMN keeper;
