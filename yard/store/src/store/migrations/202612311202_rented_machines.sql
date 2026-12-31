-- Rented lane-host history. A host name can be reused; ids cannot.
CREATE TABLE rented_machines (
    id INTEGER PRIMARY KEY,
    host TEXT NOT NULL,
    service TEXT NOT NULL,
    service_id TEXT,
    label TEXT NOT NULL,
    wanted TEXT NOT NULL,
    why TEXT NOT NULL,
    setup_step TEXT,
    leaving_step TEXT,
    question TEXT NOT NULL,
    size TEXT NOT NULL,
    hourly_price REAL NOT NULL,
    storage_price REAL NOT NULL,
    plan TEXT NOT NULL,
    monthly_limit REAL NOT NULL,
    gone INTEGER NOT NULL DEFAULT 0 CHECK (gone IN (0, 1))
) STRICT;
CREATE UNIQUE INDEX rented_machines_live_host ON rented_machines(host) WHERE gone = 0;
CREATE TABLE machine_ops (
    id INTEGER PRIMARY KEY,
    machine INTEGER NOT NULL REFERENCES rented_machines(id),
    operation TEXT NOT NULL,
    operation_key TEXT NOT NULL,
    sent_at INTEGER NOT NULL,
    answer TEXT,
    answered_at INTEGER,
    CHECK ((answer IS NULL) = (answered_at IS NULL))
) STRICT;
CREATE UNIQUE INDEX machine_ops_one_open ON machine_ops(machine) WHERE answer IS NULL;
CREATE TABLE machine_runs (
    id INTEGER PRIMARY KEY,
    machine INTEGER NOT NULL REFERENCES rented_machines(id),
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    hourly_price REAL NOT NULL,
    CHECK (ended_at IS NULL OR ended_at >= started_at)
) STRICT;
CREATE UNIQUE INDEX machine_runs_one_open ON machine_runs(machine) WHERE ended_at IS NULL;
CREATE TABLE machine_costs (
    machine INTEGER NOT NULL REFERENCES rented_machines(id),
    month TEXT NOT NULL,
    service_cost REAL,
    told INTEGER NOT NULL DEFAULT 0 CHECK (told IN (0, 1)),
    PRIMARY KEY (machine, month)
) STRICT;
CREATE TABLE machine_host_capacity (
    machine INTEGER PRIMARY KEY REFERENCES rented_machines(id),
    lanes INTEGER,
    repos TEXT NOT NULL,
    system TEXT
) STRICT;
