-- The expression keeps this index specific to Activity's name filter.
CREATE INDEX events_activity_name_at ON events (substr(name, 1), at);
