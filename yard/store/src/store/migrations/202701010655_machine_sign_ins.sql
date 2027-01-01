-- The day each machine's shared Claude sign-in was made, never the sign-in
-- itself (t-3458).
CREATE TABLE machine_sign_ins (
    host TEXT PRIMARY KEY,
    made TEXT NOT NULL
);
