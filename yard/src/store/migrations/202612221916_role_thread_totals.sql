-- How many threads each role shares with the owner, so a role's sheet reads
-- the total without counting closed history.
CREATE TABLE role_thread_totals (
    member TEXT PRIMARY KEY,
    total INTEGER NOT NULL
) WITHOUT ROWID;

INSERT INTO role_thread_totals (member, total)
SELECT member, COUNT(*) FROM topic_page_keys
WHERE place = '' AND mine = 1 AND member <> ''
GROUP BY member;

CREATE TRIGGER role_thread_total_add AFTER INSERT ON topic_page_keys
WHEN NEW.place = '' AND NEW.mine = 1 AND NEW.member <> ''
BEGIN
    INSERT INTO role_thread_totals (member, total) VALUES (NEW.member, 1)
    ON CONFLICT (member) DO UPDATE SET total = total + 1;
END;

CREATE TRIGGER role_thread_total_drop AFTER DELETE ON topic_page_keys
WHEN OLD.place = '' AND OLD.mine = 1 AND OLD.member <> ''
BEGIN
    UPDATE role_thread_totals SET total = total - 1 WHERE member = OLD.member;
END;

-- A role sheet names what a sweep covers from the alert each post raised.
CREATE INDEX role_alerts_post ON role_alerts (post);
