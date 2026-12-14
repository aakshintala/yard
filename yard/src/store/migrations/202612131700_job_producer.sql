-- pipeline.md, "A pipeline changed while tickets are open": the name of the
-- pipeline node a build job was sent for, written when it is dispatched, so a
-- result recovered after a restart is of the node that ran it, not of the
-- node the config now has in its place. Empty for a job from before.
ALTER TABLE jobs ADD COLUMN producer TEXT;
