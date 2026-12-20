-- t-1201: a stand-up chair with `activations = false` is a session. yardd
-- posts to it in the topic when the others have ended, and when it has not
-- resolved the topic `standup_wait_minutes` later raises one alert to it
-- (roles.md section 4). `chair_alert` is that alert's post, so it is raised
-- once and closed with the stand-up.
ALTER TABLE standups ADD COLUMN chair_alert INTEGER REFERENCES posts(id);
