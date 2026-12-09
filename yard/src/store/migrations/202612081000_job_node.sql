-- The pipeline node a model job runs (`docs/design/pipeline.md`, ticket P3):
-- a build or fix job may be a check repair (`repair`) or the repair of a
-- merge of main (`merge`), whose forms differ from the build's and the fix's.
-- NULL for a job started before, or one whose kind names its node.
ALTER TABLE jobs ADD COLUMN node TEXT;
