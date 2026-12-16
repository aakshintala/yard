-- t-807: a standing topic's opening post is `yardd`'s (roles.md section
-- 10), but the first build wrote it as sent by the owner. A post sent as the
-- owner is only one the owner wrote, so the roots already written are
-- rewritten. Their members, the owner and the role, stay as they are.
UPDATE posts SET sender = 'yardd'
WHERE sender = 'owner' AND id IN (SELECT topic FROM standing_topics);
