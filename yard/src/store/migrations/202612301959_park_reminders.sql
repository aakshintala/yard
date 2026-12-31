-- One delivery for each uninterrupted waiting-role interval of a park notice.
CREATE TABLE park_reminders (
    park_notice INTEGER NOT NULL,
    interval_activation INTEGER NOT NULL,
    post INTEGER NOT NULL,
    PRIMARY KEY (park_notice, interval_activation)
);
