-- t-1376: a role's newest ended job, for the dot on its picture, by one
-- keyed row however many of its jobs have ended.
CREATE INDEX activations_role_ended ON activations(role, ended_at) WHERE state = 'ended';
-- And its oldest queued job, however many wait.
CREATE INDEX activations_role_queued ON activations(role, queued_at) WHERE state = 'queued';
