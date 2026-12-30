-- The latest visible post and cursor-filtered replies of a thread exclude
-- legacy closed rows, without walking any number of those rows.
CREATE INDEX posts_topic_visible ON posts (topic, id) WHERE kind <> 'closed';
