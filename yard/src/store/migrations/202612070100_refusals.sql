-- The self-improvement run (`docs/design/roles.md`, section 4; ticket R8).
--
-- `refusals`: each `yard` command `yardd` refused from an activation, so the
-- run counts refusals by error text without reading a log. `command` is the
-- command's words, such as `ticket new`; `error` the refusal as the caller
-- saw it. Shown as `R-<id>`, which a lesson may cite as evidence.
CREATE TABLE refusals (
    id         INTEGER PRIMARY KEY,
    activation INTEGER NOT NULL REFERENCES activations (id),
    command    TEXT    NOT NULL,
    error      TEXT    NOT NULL,
    at         INTEGER NOT NULL
) STRICT;
CREATE INDEX refusals_activation ON refusals (activation);

-- The activation whose token filed the ticket; NULL for every other filer.
-- A ticket an `improve` activation files also carries the label `improve`.
ALTER TABLE tickets ADD COLUMN activation INTEGER REFERENCES activations (id);
