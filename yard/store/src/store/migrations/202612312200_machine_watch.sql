-- What the rented-machine pass remembers between two looks at one machine
-- (machines.md section 3), so a restart goes on from it. `state` is the JSON
-- of `MachineWatch`; a field it lacks reads as its default.
CREATE TABLE machine_watch (
    machine INTEGER PRIMARY KEY REFERENCES rented_machines(id),
    state TEXT NOT NULL
) STRICT;
