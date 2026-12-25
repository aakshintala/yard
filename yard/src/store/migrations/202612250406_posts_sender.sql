-- Who has ever posted, for the retired roles of `GET /api/nav`
-- (console-api.md): `Store::retired_roles` seeks each sender's name here
-- rather than reading every post. It is on an expression, which no other
-- query writes, so that the planner takes it for none of them: on `sender`
-- alone it took it for board reads, which then read every closed thread.
CREATE INDEX posts_sender ON posts (sender || '');
