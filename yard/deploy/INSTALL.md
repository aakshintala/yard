# Installing yardd

yardd runs as a systemd system unit, so it starts at boot with nobody logged in. These steps are for the box (Linux).

1. Build and install both binaries:

   ```sh
   cargo build --release
   sudo install -m 755 target/release/yard target/release/yardd /usr/local/bin/
   ```

2. Make the `yard` user and group. Add each lane user to the group so their CLI can reach the socket (mode 0660):

   ```sh
   sudo useradd --system --create-home --home-dir /var/lib/yard yard
   ```

3. Write `/etc/yard/yard.toml` from `yard.example.toml`. Point `database`, `[service] socket` and `[service] backup_dir` at paths the `yard` user owns, for example under `/var/lib/yard`; put `backup_dir` on the second disk. `[service] host` names the `[hosts]` entry yardd runs passes on.

4. Install and start the unit:

   ```sh
   sudo install -m 644 deploy/yardd.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now yardd
   ```

5. Check it: `YARD_CONFIG=/etc/yard/yard.toml yard status`. Logs: `journalctl -u yardd`.

The CLI talks to yardd over the socket. `yard --direct` opens the database itself; use it only for tests and recovery while yardd is stopped.
