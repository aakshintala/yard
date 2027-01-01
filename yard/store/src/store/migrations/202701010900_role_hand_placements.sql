-- The threads whose machine a person chose. yardd moves none of them off a
-- machine that is down (t-3460). A thread placed before this table counts as
-- one of them: nothing tells an older `yard role host --subject` from a
-- machine yardd chose, and a wrong guess would lose its conversation.
CREATE TABLE role_hand_placements (
    role TEXT NOT NULL,
    subject TEXT NOT NULL,
    PRIMARY KEY (role, subject)
) STRICT;
INSERT INTO role_hand_placements (role, subject)
SELECT role, subject FROM role_placements;
