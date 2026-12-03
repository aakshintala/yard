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

## Upgrade

1. Build the new binaries, then stop the service and install them and the unit file, which may have changed:

   ```sh
   cargo build --release
   sudo systemctl stop yardd
   sudo install -m 755 target/release/yard target/release/yardd /usr/local/bin/
   sudo install -m 644 deploy/yardd.service /etc/systemd/system/
   sudo systemctl daemon-reload
   ```

2. Start it: `sudo systemctl start yardd`.

When the new build has a migration the old one does not know, `yardd` first writes a copy of the database to `[service] backup_dir`, named `yard-before-<last applied migration>.db` (`yard-before-user_version_<n>.db` for a store from before migrations were named), then migrates. If the copy cannot be written, `yardd` does not start and the database is untouched. A migrated database is refused by the old binary, so to go back to the old build, restore this copy (below) as well as installing the old binaries. The copy is not pruned by `backup_keep`; delete it by hand once the upgrade has proved itself. The same copy is made if the `yard` CLI is the first to open the database after an upgrade, so run `yard` as a lane user only after `yardd` has started.

## Restore

To put the database back to a backup, either the `yard-before-*.db` copy from an upgrade or one of the hourly `yard-<unix time>.db` files:

```sh
sudo systemctl stop yardd
sudo -u yard cp /path/to/backup_dir/yard-before-<migration>.db /var/lib/yard/yard.db
sudo rm -f /var/lib/yard/yard.db-wal /var/lib/yard/yard.db-shm
sudo systemctl start yardd
```

Use the `database` path from `yard.toml` in place of `/var/lib/yard/yard.db`. Remove the `-wal` and `-shm` files: they belong to the database that was replaced, and SQLite would apply them to the restored one. Whatever the service recorded after the backup is lost. To go back to an older build, install its binaries before the start.
