-- A role restart survives yardd stopping while the running job is cancelled.
CREATE TABLE activation_role_restarts (
    activation INTEGER PRIMARY KEY REFERENCES activations(id)
);
