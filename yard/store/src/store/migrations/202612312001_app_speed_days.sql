-- Permitted metadata for an app's daily speed summary. Figures remain in
-- speed_figures, keyed by the same day and device.
CREATE TABLE app_speed_days (
    day TEXT NOT NULL,
    device TEXT NOT NULL,
    app_version TEXT NOT NULL,
    system_version TEXT NOT NULL,
    PRIMARY KEY (day, device)
) STRICT;
