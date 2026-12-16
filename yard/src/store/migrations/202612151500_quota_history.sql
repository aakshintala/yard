-- console-api.md, System, Fuel (t-453): a reading per subscription, at most
-- every 15 minutes, kept 30 days, for the burn rate. `quota_readings` keeps
-- one current reading per provider for picks; this is their history.
CREATE TABLE quota_history (
    provider     TEXT    NOT NULL,
    quota_key    TEXT    NOT NULL,
    at           INTEGER NOT NULL,
    percent_left INTEGER NOT NULL,
    resets_at    INTEGER,
    PRIMARY KEY (provider, quota_key, at)
) STRICT;
