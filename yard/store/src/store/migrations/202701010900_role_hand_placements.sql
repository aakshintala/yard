-- The threads whose machine a person chose. yardd moves none of them off a
-- machine that is down (t-3460). The moves made so far were all asked by hand;
-- an older `yard role host --subject` left nothing that tells it apart.
CREATE TABLE role_hand_placements (
    role TEXT NOT NULL,
    subject TEXT NOT NULL,
    PRIMARY KEY (role, subject)
) STRICT;
INSERT INTO role_hand_placements (role, subject)
SELECT DISTINCT role, subject FROM role_moves WHERE state IN ('done', 'abandoned');
