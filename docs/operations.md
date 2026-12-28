# Running Filgruvan

Start with [the handbook](guide.md) for client behavior and [the review](correctness-review.md) for known failure scenarios. This guide covers the single-server deployment with the sync review fixes. Use the [installation instructions](install.md#set-up-a-server) for the exact host commands.

## Choose an installation

- **Local evaluation on a Mac** — install Rust 1.90 or newer and Xcode. Run `make dev` at the repository root and open <http://localhost:8443>. The simulated identity provider uses port 8444. Ann is an administrator. Bob and Cleo are regular users. Eve lacks the sign-in group. Use separate browser profiles for two users. Stop with Control-C. State persists under `server/target/dev`. The simulator lets you select an identity, so keep it local and use test files only.
- **Mac or Ubuntu with network storage** — follow the [NAS and service installation](install.md#1-prepare-the-nas) and the checklist below. The host runs one Rust process serving the API and [web interface](../server/web). Pocket ID is a separate service.
- **Hosted** — follow the [AWS guide](../deploy/aws/README.md) or [single rented server guide](../deploy/digitalocean/README.md). Adapt the storage and recovery plan to the host.

## Initial deployment checklist

1. Choose stable hostnames for the files service and Pocket ID. Confirm clients can reach both and trust their certificates. The files service must also reach the issuer.
2. Mount the store and verify the intended export is mounted and writable by the service account. Keep the SQLite data directory local. A writable empty mount point can conceal a missing volume. Confirm the mount before initialization.
3. Copy [Pocket ID's sample environment](../deploy/pocket-id/.env.example) to `.env` beside the [Compose file](../deploy/pocket-id/compose.yaml). Set APP_URL and a persistent ENCRYPTION_KEY. Install the certificate and key at the configured paths. Follow the [Pocket ID steps](install.md#2-configure-pocket-id). Restrict initial access until you have claimed the first administrator account.
4. Register the confidential client with the files origin plus `/auth/callback` and `/auth/backchannel-logout`. Add the initial administrator to both configured groups. Keep the client secret in the separate file named by `client_secret_file`.
5. Build and install using the [host instructions](install.md#3-install-the-server). Configure the installed TOML using the [annotated example](../server/filgruvan.example.toml). Relative paths resolve from the configuration directory. The Linux service grants write access to the default mount. Review [ReadWritePaths](../deploy/linux/filgruvan.service) if changing that path.
6. For a **new** installation, run `init` once under the service identity. Make an offline copy of the master key immediately. For existing data, use [restore](#restore-a-server) instead. Run `check` and confirm the expected storage capacity, certificate if configured, and issuer before starting the service.
7. Start the service and run the [first sign-in check](guide.md#first-sign-in). Confirm a regular user can open a shared folder, a viewer cannot edit it, and a change on one device reaches another. Inspect Overview and confirm a database backup appears before entrusting data to the installation.

### Commands and locations

| Setting | Ubuntu | macOS |
|---|---|---|
| Service identity | filgruvan | _filgruvan |
| Configuration directory | /etc/filgruvan | /usr/local/etc/filgruvan |
| Local data | /var/lib/filgruvan | /usr/local/var/filgruvan |
| Default store | /mnt/filgruvan | /usr/local/var/filgruvan/nas |
| Logs | `sudo journalctl -u filgruvan -n 100` | `sudo tail -100 /usr/local/var/log/filgruvan.log` |

Use the appropriate command prefix for every administrative operation. For example, on Ubuntu run

```sh
sudo -u filgruvan filgruvan check
```

On macOS run

```sh
sudo -u _filgruvan /usr/local/bin/filgruvan --config /usr/local/etc/filgruvan/filgruvan.toml check
```

Replace the final word with the desired [subcommand](../server/src/main.rs). Use `serve` through the service manager. For a maintenance window stop the service first, then start it after checks succeed.

| Operation | Ubuntu | macOS |
|---|---|---|
| Stop | `sudo systemctl stop filgruvan` | `sudo launchctl bootout system/com.twarge.filgruvan.server` |
| Start after stop | `sudo systemctl start filgruvan` | `sudo launchctl bootstrap system /Library/LaunchDaemons/com.twarge.filgruvan.server.plist` |

## Routine administration

### Administration

Being signed in isn't enough to manage the server or to read its activity. Both are for administrators, and the activity also for members of `audit_group`:

- **Only in a browser.** The sign-in of a Mac, phone or Linux computer lasts for months and never opens administration, whoever's it is.
- **Only with a fresh passkey.** Pocket ID asks for it, also if the person is signed in there. Filgruvan checks that it was the same person and just now, and opens administration in that browser for ten minutes. Each time is in the [activity](audit.md) as `open_administration`. Pocket ID itself takes a passkey from up to a minute ago for a new one.
- **Not without Pocket ID.** While it can't be reached, nobody can open administration, and what was open closes within ten minutes. The [commands](#commands-and-locations) on the server's own machine work without it: `check`, `verify`, `restore` and `rotate-key`. To keep someone out during an outage, stop the service.

To have the passkey also before each risky action, set this and restart:

```toml
[sign_in]
confirm_risky_actions = true
```

It is off unless you set it. The risky actions are removing a person or space, changing who is in a space or group or ending a share, making a key for the activity or a token for SCIM, adding a cache, and allowing more with public links or for agents. A passkey is good for one of them, once, within two minutes.

A provider other than Pocket ID has to support `prompt=login` and say when someone used their passkey (`auth_time`). Without that, administration stays closed.

**When Pocket ID refuses someone**, their public links and their keys for the activity rest, until it vouches for them again. Filgruvan learns of it at once if Pocket ID reports it, and otherwise when it next checks one of their devices, within the hour. Signing out of Pocket ID in a browser doesn't count as that.

### What there is to do

**People and permissions.** Pocket ID supplies identities and group membership. Confirm a new user has signed in before looking them up for sharing. Use **Groups** for locally managed groups, and to have Pocket ID send [its groups' names and changes](sharing.md#names-and-changes-from-pocket-id). Use **Shared folders** to review grants. Use team spaces for shared storage with its own quota. An administrator can manage shares without automatically seeing their contents in the UI. The host can decrypt files. See [storage and trust](encryption.md).

**Public links.** They are off until you switch them on under **Public links**, where you can also demand a password or an end, and turn off any link. Visitors then reach the server without signing in, so it has to be reachable for them. Restoring a backup switches them off: look through the list before switching them on again, as links that were turned off since the backup are in it. Each also rests until its maker has signed in again. Behind a reverse proxy all visitors count as one. See [public links](public-links.md).

**Labels.** Under **Labels** you choose what people can label files with, such as `CUI`, see what has a label, and can take one off. Public links never show what has one. See [labels](labels.md).

**Agents.** Claude and others can read files for the people who connect them, once you switch that on under **Agents**. What they read leaves your server, so decide first what your agreements let you send to the company behind them. Shared spaces stay closed until you allow each one. Agents can download whole files unless you switch that off there. They can also read labelled files, such as `CUI`, until you bar that label there: do so before you switch agents on. Restoring a backup switches agents off and disconnects them all. See [agents](agents.md).

**Auditing.** Members of `audit_group`, if it is set, can read all activity without being administrators. Programs read it with a key. Have one on another machine store it, if whoever runs this server must not be able to change the record. See [the audit log](audit.md).

**Policy changes.** Restart after editing TOML. The activity then has the old and new settings. The server loads renewed certificates automatically. With `sync_kept_folders = false`, each Mac manages downloads separately. Existing shared choices remain stored. With `desktop_and_documents = "off"`, new enrollment is unavailable and existing enrollments continue. Enabling `full_timelines` can disclose earlier names to current readers. Review that choice with owners. So can `viewers_see_past`, which shows viewers earlier versions and deleted files. A server from before a setting refuses to start with it, so take the line out before going back to an older one.

**Offices with many Macs.** Macs with an older copy fetch only what changed in a file. If large files still fill an office's internet line, put [a cache](office-cache.md) there: *Caches* on the website gives a line to paste on a machine in that office. After updating the server, do so again to update the cache.

**Capacity.** Monitor both local disk and the store. [Space usage](../server/src/model.rs#L1319) includes retained versions and items in Trash. An object reused across versions of one item counts once for it. Copies on different items can count separately. The physical store also needs room for staged transfers, delayed purges, backups and snapshots. Moving a file to Trash may leave quota unchanged.

**Retention.** Defaults from the [configuration](../server/filgruvan.example.toml) and [maintenance loop](../server/src/app.rs#L153) are below. Cleanup runs periodically, so deadlines are approximate.

| Setting | Default | Meaning |
|---|---|---|
| versions | 50 | Retained versions per file |
| trash_days | 30 | Age at which ordinary Trash entries expire |
| purge_days | 7 | Delay before removal of unreferenced stored objects |
| backups | 72 | Database backup count, independent of elapsed days |
| audit_days | 365 | [Activity](audit.md) retention, at least 1 |
| Internal upload and answer cleanup | 2 days | Abandoned uploads and old commit receipts become eligible for cleanup |

### Upgrading from the reviewed build

Pause writes and update the Apple clients first, then the server. Reload open browser tabs. Old clients omit revision checks and the new server will reject their Trash and link-target requests. An older server cannot enforce the new checks. Opening the database adds the commit receipt table automatically. Receipts from before the upgrade may require resubmission. See [write compatibility](review-writes.md).

Plan for higher storage use from recoverable immediate deletes. Multipart uploads flush each accepted part and read it back. Parts that came before a server restart are read again when the upload finishes, which can take minutes for a very large file. Check available space and measure upload times on your storage. See [upload verification](review-storage.md) and [Mac policy migration](review-mac.md).

Record the running revision and configuration. Preserve the database, store and matching key before upgrading. Build with `make server` and use the appropriate installer. Both installers restart a running service. Check logs, run `check` and repeat the two-way sync test. Update clients together for features that span server and extension. For rollback, preserve the previous binary and its compatible data set. Check schema compatibility before using an older binary.

### Updating the package

On Ubuntu, with the `filgruvan-server` package:

```sh
sudo apt install ./filgruvan-server_*.deb
```

Before anything is replaced, the running server stops and its database is copied to `/var/backups/filgruvan-server`. If that fails, the old version starts again and the update is off. Otherwise the new version starts, and `apt` reports an error if it doesn't keep running for five seconds. The last five copies are kept. They are on the server's own disk, unencrypted like the database itself, and only root can open them. A stopped server is copied too, and stays stopped.

**If the new version didn't start**, go back to the old one with the copy from before the update:

```sh
sudo systemctl stop filgruvan
sudo ls /var/backups/filgruvan-server
sudo mkdir -m 0700 /root/filgruvan-newer && sudo sh -c 'mv /var/lib/filgruvan/filgruvan.db* /root/filgruvan-newer/'
sudo sh -c 'cp -p /var/backups/filgruvan-server/COPY/filgruvan.db* /var/lib/filgruvan/'
sudo apt install --allow-downgrades ./filgruvan-server_OLDER.deb
sudo systemctl start filgruvan
```

**If the new version did run**, don't use that copy. Clients aren't told that the database went back in time, and could miss changes. Stop the server, install the older package and [restore](#restore-a-server) a backup from before the update with `restore NAME`. What was changed since then is lost on the server.

Removing or purging the package leaves `/etc/filgruvan`, `/var/lib/filgruvan`, the copies and the stored files. Settings that a new version adds have defaults. The annotated ones are in `/usr/share/filgruvan-server/filgruvan.example.toml`.

## Backups and verification

The server periodically makes a consistent copy of the local database and encrypts it on the store. It checks hourly and normally writes after changes or new activity, with a daily copy even when idle. A database backup refers to file objects. It contains no independent copy of those objects. A retained backup can outlive objects that have been purged.

Keep a separate recovery set containing a consistent store snapshot with its database backup, the matching offline master key, configuration and the Pocket ID data and settings needed to restore identities. Preserve key generations needed by older snapshots. Test recovery on an isolated copy before relying on it.

- `restore --list` lists available database backups. Check timestamps against recent activity.
- `check` checks configuration, storage, certificates where configured and issuer connectivity. A running process can still return storage errors while waiting for a mount.
- `verify` reads stored objects referenced by the database's object table. Allow time and storage bandwidth. Investigate any reported damage before reopening service. A successful read cannot prove that a database backup includes every recent edit.
- `rotate-key` requires a stopped service. Preserve the original recovery set. The command rewraps objects and backups and clears unfinished uploads. On interruption retain the key file in place and inspect the error before retrying. After success, back up the new key offline and verify the store.

## Restore a server

1. Stop the service. Keep clients disconnected and preserve unsent local changes outside Filer. Record the last good time and snapshot the current state before recovery.
2. Restore the configuration, matching master key and intended store. If the store was lost, recover its independent snapshot first. A key and an empty store cannot reconstruct files.
3. Preserve the old local data directory, including `filgruvan.db` and any SQLite side files, together. Provide a clean writable data directory. If the NAS is mounted underneath it on macOS, leave the mount in place and move only the local database files together. The restore command refuses to overwrite an existing database.
4. Under the service identity, run `restore --list`. Choose a consistent backup and run `restore NAME` with the listed basename, or `restore` for the latest. Do not run `init` first.
5. Run `verify` and `check`. If files are missing, keep the service stopped and locate a matching snapshot. After success start with client access restricted. Inspect current and historical versions, packages, shares and group membership.
6. Sign in and look at **Public links**, **Agents**, **Caches** and **Groups**. The backup may hold what was taken away since, such as the session of a lost Mac. So a restore ends all sign-ins and deletes all keys for the activity, the token for SCIM and the caches. Set up anew what you still need.
7. Reconnect one test Mac first. Devices keep their files and say *Sign in again. The server was restored from a backup.* On a Mac choose **Add Server…**, on an iPhone or iPad **Add New Server…**, on Linux use `filer sign-in`, each with the same address and the same person. They then go on where they were. Don't sign them out instead: that removes their files, which may be newer than the backup. The same happens to a device that first signed in after the backup, as the restored server doesn't know it. Copy its files elsewhere before it connects.
8. The restored database changes the cursor epoch and clients must compare again. Deleted files may return. Recent saves may be missing. Compare against preserved copies and review conflicts before reconnecting other devices. Files that are as they were in the backup keep their revisions, so Macs don’t download them again and offline edits to them save normally. Each restore gives later changes revisions of their own. An offline save based on a change that the backup doesn’t have creates a conflict copy. Keep both copies until compared.

## Development and support

Run `make test-server` for Rust tests, `make test-app` for Xcode tests and `make test-live` for the driver against a development server. `make test` runs all three. Regenerate the project with `make project` after changing [project.yml](../mac/project.yml). The [test driver](../scripts/test-live.sh) and a manual Finder test cover different behavior.

For a second local instance with independent download choices, run `cargo run --example dev -- target/dev-second 8453 apart` from the server directory. It uses ports 8453 and 8454. Keep test accounts separate from real drives. For support, record versions, operation order, timestamps, connectivity and any errors. Exclude private file contents, credentials and keys from reports.
