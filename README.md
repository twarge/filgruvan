# Filgruvan

[User handbook and sync internals](docs/guide.md) · [Server operations](docs/operations.md) · [Audit log](docs/audit.md) · [Correctness review](docs/correctness-review.md)

Filgruvan syncs files across your Macs and Linux computers and gives you a web
interface to the same folders. Run the server on a Mac or Linux machine and store the encrypted
files on a UniFi NAS.

- **Finder** uses the same File Provider framework as iCloud Drive. Files
  download when you open them. Finder shows upload progress and syncs tags
  and the Trash, and shows small pictures of files that aren't downloaded.
  If two people save conflicting edits, Filgruvan keeps both
  versions. When macOS presents a document package such as an `.rtfd` as
  one item, Filgruvan syncs the whole package in one operation.
- **History** lets you browse a folder as it looked before a change and
  restore individual files or the whole folder, much like Time Machine.
- **Keep folders downloaded** on all your Macs, for work without a connection.
  A new Mac gets them by itself if they fit.
- **Timeline** lists when a single file was changed and by whom.
- **Share** any folder with people or groups, to view or to edit. It appears
  beside *My Files* in their Finder and stays shared when someone renames it.
- **Public links** let anyone see and download a file or folder without an
  account, with a password and an end if you like. Administrators switch them on.
- **Siri and Shortcuts** find a file by name, open it and copy its link.
- **Search** by name and by what documents say, on the web, in Finder and in
  Spotlight (from macOS 26), also for files that aren't downloaded.
- **On Linux**, a small service keeps `~/Filer` in sync, with or without a desktop.
- **On the web**, search as you type, browse, upload, preview, share and restore files. Admins
  can manage users, groups, shared folders and spaces, quotas and devices,
  review activity and check storage, encryption and backups.
- **Audit** who did what, from where and when, on the web or with
  [a read-only API](docs/audit.md) for other programs.
- **Sign in** with a passkey through [Pocket ID](https://pocket-id.org).
  People have no other password here. Only public links can have one.

```
  Finder ── Filgruvan.app ─┐                        ┌─ database, master key (local disk)
  Linux ─── filer ─────────┼─ TLS 1.3 ── server ────┤
  Browser ─────────────────┘                │       └─ encrypted files, backups (UniFi NAS)
                                        Pocket ID
```

## Encryption and FIPS coverage

The server can decrypt files to generate previews, share files and serve them
to browsers. Anyone who controls the server can read the files too. Encryption
is server-side, not end-to-end. The NAS holds encrypted files under random
names. The master key stays on the server.

The server generates an AES-256-GCM key for each file and wraps it with the
master key using AES Key Wrap. Connections require TLS 1.3 with AES-GCM and
either P-256 or P-384.

Filgruvan uses the operating system's cryptographic module. FIPS 140-3
validation depends on the module version and platform.

| Where | Module | Certificate |
| --- | --- | --- |
| Ubuntu Pro 24.04 | OpenSSL 3.0.13, FIPS mode | [#5115](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5115) |
| Ubuntu Pro 22.04 | OpenSSL 3.0.2, FIPS mode | [#4794](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/4794) |
| macOS 15, Apple silicon | Apple corecrypto, user space | [#5184](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5184) |
| macOS 26 | Apple corecrypto | [in review](https://csrc.nist.gov/projects/cryptographic-module-validation-program/modules-in-process/modules-in-process-list) |
| macOS 27 | Apple corecrypto | none listed as of December 2026 |

For an audit, check the scope of each certificate.

- **Server.** Each certificate covers a specific build and hardware.
  Canonical recommends `fips-updates`, which adds security fixes to the
  tested build. Check *Overview* for the build in use and ask your assessor
  whether they require the exact build tested.
- **Macs.** Each Mac handles its end of the TLS connection. FileVault
  protects downloaded files on disk.
- **Linux computers.** `filer` uses the system's OpenSSL, so the first two rows
  hold there too. It doesn't encrypt the files on that computer's disk.
- **Pocket ID and browsers.** Both handle sign-ins, and browsers also handle
  open files. Their cryptography falls outside this table.

Module validation doesn't certify Filgruvan as a product.

## Set up a server

For an existing installation, read the [upgrade instructions](docs/operations.md#upgrading-from-the-reviewed-build) before switching versions.

For AWS, give an agent with access to your account the
[AWS deployment guide](deploy/aws/README.md).

Without a NAS, you can run both services on
[one rented server](deploy/digitalocean/README.md).

Choose separate hostnames for Filgruvan and Pocket ID, even if they run on
the same machine. Each hostname needs a certificate your Macs trust.

### 1. Prepare the NAS

1. Create a shared drive named `filgruvan` in UniFi Drive.
2. Enable NFS under *Settings › Services* and allow the server's IP address.
3. Set the squash mode to *Collaborative*.
4. Enable snapshots if available. They let you recover from changes the
   server makes by mistake.

### 2. Configure Pocket ID

Copy `deploy/pocket-id`, copy `.env.example` to `.env`, fill it in and put the
certificate in `tls/`.
On Linux, give the container user (UID 65532) ownership of `data/` and `tls/`.

Run `docker compose up -d` and immediately open `https://id.example.com:1411`.
**The first visitor becomes the administrator.**

1. Create the groups `filgruvan-users` and `filgruvan-admins` and join both.
2. Create a confidential (non-public) OIDC client.
3. Set the callback URL to `https://files.example.com/auth/callback` and the
   back-channel logout URL to `https://files.example.com/auth/backchannel-logout`.
4. Save the client ID and secret for step 4.

### 3. Install the server

Choose the instructions for your host.

**3a. On Ubuntu Pro 24.04.** Turn on FIPS mode first. It replaces the kernel
and OpenSSL, so do it on a fresh machine.

```bash
sudo pro enable fips-updates && sudo reboot
```

After reboot, check that `/proc/sys/crypto/fips_enabled` contains `1`.
Add the NAS mount to `/etc/fstab`, substituting your address and export path.

```
192.168.1.20:/var/nfs/shared/filgruvan /mnt/filgruvan nfs softerr,timeo=100,retrans=3,noatime,nosuid,nodev,_netdev,nofail,retry=10000,x-systemd.mount-timeout=infinity,x-systemd.before=filgruvan.service 0 0
```

The last three options have the server wait for the NAS when the machine starts.
Then install the `filgruvan-server` package from the
[releases page](https://github.com/twarge/filgruvan/releases). The one called
`filgruvan` is the client, for computers that are to have the files.

```bash
sudo apt install nfs-common ./filgruvan-server_*.deb
```

Or build it yourself, with [Rust](https://rustup.rs):

```bash
sudo apt install build-essential pkg-config libssl-dev nfs-common poppler-utils
```
```bash
make server && sudo deploy/linux/install.sh
```

To go from that to the package, just install it: it shows the commands to run
first. [How updates work](docs/operations.md#updating-the-package).

**3b. On a Mac** with Xcode and Rust. The installer also mounts the NAS at
every start.

```bash
make server && sudo deploy/mac/install.sh 192.168.1.20:/var/nfs/shared/filgruvan
```

### 4. Configure and start Filgruvan

| Host | Configuration directory | Service account |
| --- | --- | --- |
| Linux | `/etc/filgruvan` | `filgruvan` |
| Mac | `/usr/local/etc/filgruvan` | `_filgruvan` |

In that directory, edit [`filgruvan.toml`](server/filgruvan.example.toml)
and enter the Pocket ID client ID. Save the client secret in `pocket-id.key`
and the certificate and private key in `tls/`. Give the service account
ownership and restrict read access to that account. The server picks up
renewed certificates automatically.

On Linux, initialise the store once, check the configuration and start the service.

```bash
sudo -u filgruvan filgruvan init
```
```bash
sudo -u filgruvan filgruvan check
```
```bash
sudo systemctl enable --now filgruvan
```

On a Mac, add `--config /usr/local/etc/filgruvan/filgruvan.toml`, use
`sudo -u _filgruvan`, and start it with:

```bash
sudo launchctl bootstrap system /Library/LaunchDaemons/com.twarge.filgruvan.server.plist
```

### 5. Back up the master key

Keep an offline copy of `master.key` somewhere safe, separate from the NAS.
**Losing the key makes every file and backup unreadable.**

### 6. Use your own logo

As an administrator, open *Overview* on the web and choose a picture under
*Logo*. It takes the place of Filgruvan's icon and name at the top left. You can
give one for light screens and one for dark ones. A single one serves for both.

## Set up a Mac

1. Run `make app`, move Filgruvan.app to Applications and open it. On the Mac
   it is shown as *Filer*, also in Finder. The file keeps its name.
2. Enter the server address, sign in and click *Enable* when Finder prompts you.
3. Leave *Open at login* enabled so the app receives changes from other devices.

### Set up an iPhone or iPad

Build the *Phone* scheme in Xcode for iOS 18 or later. Sign in, then open the
Files app, tap *Browse* and *Filer*, and choose *Turn On*. iOS asks this
once. When you sign out, files that never reached the server are copied to
*On My iPhone › Filer*.

### Use Siri and Shortcuts

On a Mac, iPhone or iPad, say these to Siri, or find them in the Shortcuts app
and in Spotlight:

- "Find a file in Filer" searches by name, also for files that aren't on the device.
- "Open a file in Filer" asks for its name, downloads it and opens it.
- "Copy a link in Filer" copies its web address, for people who can already open it.
- "Is everything synced in Filer?"

In your own shortcuts, these actions pass files, links and answers on to others.
The names are looked up on the server each time, so Siri keeps no list of them.
On a Mac, programs and files of unknown kinds are only shown in Finder, never started.

### Connect another server or account

From the menu bar, choose *Account…*, then *Add Server…*. Click *Enable* in
Finder. Each server appears under a name taken from its address and syncs
independently: `files.twinleaf.com` is *Twinleaf*, which Finder shows as
*Filer - Twinleaf*. With only one server, Finder just says *Filer*. If
one goes offline or signs you out, the others keep syncing. The menu bar icon
flags problems and the menu identifies the affected server. *Sign Out…*
removes only that server's files from this Mac.

Signing back in to the same account preserves local files and pending edits.
To use a different account on the same server, sign out of Pocket ID in your
browser first. Finder adds a separate location labelled with the user's name.

To give a drive another name in Finder, choose *Rename…* in the same window.
Your files, pending edits and Finder tags stay as they are, but a download may
break off and start again later. The drive's folder in `~/Library/CloudStorage`
is renamed too, so update any script that uses its path. *Use Default* brings
back the name taken from the address.

### Keep Desktop and Documents in Filgruvan

On macOS 15 or later, a Mac can keep both folders in *My Files*. Allow it on
the server with `desktop_and_documents = "allow"` in `filgruvan.toml`, or with
`"suggest"` to have the app mention it once. Each person then turns on *Keep
Desktop and Documents here* under *Account…*, and macOS asks them to confirm.
It takes both folders or neither, and iCloud must not have them.

All Macs of one person share the same two folders. Move Git repositories and
databases elsewhere first, see [Limitations](#limitations). While it is on, the
drive can't be renamed. Signing out turns it off.

**It is off by default because it hasn't been tried with real folders yet.** Try it
with a spare Mac or macOS account and a backup before you allow it.

## Set up a Linux computer

The Linux client is new, so keep a copy of
important files elsewhere for now. It needs the folder to be on a disk of the
computer itself, such as ext4. Network drives and most USB sticks can't do
what it needs, and it says so.

1. Install the package for your system from the
   [releases page](https://github.com/twarge/filgruvan/releases): the `.deb` on
   Ubuntu 24.04 or later and Debian 13, or the `.rpm` for your version of Fedora.

   ```bash
   sudo apt install ./filgruvan_*.deb
   ```
   ```bash
   sudo dnf install ./filgruvan-*.rpm
   ```

   Or build it for yourself alone, with [Rust](https://rustup.rs), a C compiler,
   `pkg-config` and OpenSSL's development files:

   ```bash
   make linux && linux/install.sh
   ```

   To go from that to the package, first delete `~/.local/bin/filer` and
   `~/.config/systemd/user/filer.service`, or the old one keeps running.
2. Sign in. Your browser opens, and your files then arrive in `~/Filer`.

   ```bash
   filer sign-in files.example.com
   ```
3. See how it is going.

   ```bash
   filer status
   ```

**Without a browser**, as over SSH, `filer sign-in` shows an address instead. Open it
on any computer and sign in there. The page shows a code to type in at the
terminal. The server needs a version that can do this. To keep syncing
while nobody is signed in to that computer, run `loginctl enable-linger`.

All files are downloaded, so they have to fit on the disk. The service starts
by itself when you sign in to the computer.

| Command | What it does |
| --- | --- |
| `filer sign-in <address>` | Adds a server. A second one gets a folder of its own, such as `~/Filer - Example` |
| `filer status` | Shows what is going on and which files need a look |
| `filer delete`, `filer put-back` | Answers when 500 or more files were deleted at once. Until then, the server keeps them |
| `filer sign-out` | Sends what is new, then takes the files off the computer |
| `journalctl --user -u filer` | Shows what the service has been doing |

If the server was restored from a backup, `filer status` says so. Sign in again
with `filer sign-in <address>`; the files stay and syncing goes on.
If the server ends the session, the files are removed from the computer. What
was never sent stays, in a folder such as `~/Filer - Not Sent 2026-12-23`.
[How it works](docs/linux-client.md) · [How the packages are made](docs/linux-packages.md)

## Sharing a folder

In Finder, right-click a folder in *My Files* and choose *Share with…*. On the
web, use the folder's menu. Type a name, email address or group, then choose
*Can view* or *Can edit*. You can share any folder, at the top level or
deeper, and end the share in the same place.

- **Everyone sees the same folder.** If someone who can edit renames it, the
  new name appears for all, and no files are sent again.
- **Only the owner's side moves, deletes or shares it.** Others can leave it
  on the web. In a shared space, everyone who can edit the space may share.
- **Who can only view** sees what is there now, not earlier versions or what
  was deleted. Set `viewers_see_past = true` in `filgruvan.toml` and restart
  the server to show those to viewers too.
- **When access ends**, the files disappear from that person's Mac. Changes
  that hadn't been sent yet go to *Recovered* in their *My Files*. So does what
  someone saves in a folder that they can only view.
- **Storage** counts towards the folder's owner.
- **In Finder**, a shared folder has two people on its icon, and beside its name
  whose it is. Finder asks first when a move changes who can see something.

The Mac says when someone shares a folder with you, a file stays unsynced, two
people saved the same file at once, a change of yours went to *Recovered*, the
server signed you out, or 500 or more files were deleted, with a button to put
them back. These notifications never name a file. Turn them off in the account
window.

People and Pocket ID groups can be chosen once someone has signed in.
Administrators can make more groups under *Groups*, and see or end every share
under *Shared folders*. They see who shares what, but not the contents.
To show *Filgruvan Users* instead of `filgruvan-users`, and to hear at once when
someone leaves a group, choose *Set up…* there and enter what it shows [in Pocket
ID](docs/sharing.md#names-and-changes-from-pocket-id).
[How sharing works](docs/sharing.md) has the details.

## Public links

For someone without an account, choose *Public links…* in the menu of a file or
folder on the web, or *New Public Link…* in the Mac's *Share with…* window for
folders. Whoever has the link can see and download what is there, now and
later, but not change it.

- **They are off at first.** An administrator switches them on under *Public
  links*, and can ask for a password or an end for each.
- **Copy the address at once.** Filgruvan doesn't keep it. If it gets lost,
  give the link a new one.
- **Turn it off** in the same place, or under *Your public links*. A link also
  stops when you may no longer share the item, or it goes in the Trash.

[How public links work](docs/public-links.md) has the details, and what
visitors can't see.

## Keeping folders downloaded

Right-click a folder or file in Finder and choose *Keep Downloaded*. It gets a
pin, and all Macs signed in as you download it with everything in it, now and
later. On the web, use *Keep on my Macs*. The choice is yours alone: people you
share a folder with don't see it.

*Remove Download* takes the files off this Mac. If the folder is kept, that
also ends the keeping on your other Macs. They leave the files in place until
they need the space. Used on something inside a kept folder, it makes an
exception for that.

- **Small disks.** Before accepting a new choice automatically, Filer looks at
  what is still to be downloaded and aims to leave at least 10% of the disk or
  20 GB free, whichever is larger. If it doesn’t fit, use the switches in the
  account window to decide what to keep on this Mac.
- **Time.** macOS decides when to download. It usually starts within a minute or
  two, but can wait longer on a busy Mac. Open the folder to get it at once.
- **Finder's *Download Now*** gets files for this Mac and keeps nothing.
- **A list for one Mac.** Turn off *Sync kept folders with my other Macs* in the
  account window, and the two commands are about this Mac only. It starts with
  what it keeps now, and nothing is removed. Turn it on again, and what either
  this Mac or the others keep is kept on all.
- **A list for each Mac on a server.** Set `sync_kept_folders = false` in
  `filgruvan.toml` and restart the server. The switch is then off for everyone,
  and the website has no *Keep on my Macs*.

Filgruvan has to be open for a choice made elsewhere to arrive. The server and
the Macs both need a version that can do this.
[How it works](docs/keep-downloaded.md)

## Seeing who changed a file

In Finder, right-click a file or package and choose *Timeline of Changes…*.
On the web, choose *Timeline of changes* in the file's menu. It lists who
changed the contents and when, the newest first, and who added, renamed,
moved, deleted or restored the file. Saves by one person with less than ten
minutes between them share a line, for up to an hour.

You can open or restore any version that Filgruvan still keeps. The list itself
stays complete for as long as the file exists, also after old versions are
gone.

In a shared file's timeline, people don't see renames, moves and trips to the
Trash that happened where they can't see, as before it was shared. Set
`full_timelines = true` in `filgruvan.toml` and restart the server to show
them to everyone who sees the file.

The times are the server's. Where the file has a clearly different date of its
own, as after working offline, you see that too. For a package, the list
doesn't say which files inside changed.

## Going back in time

In Finder, right-click a file or folder and choose *Browse History…*. You can
also open it from the menu bar icon. On the web, click the clock above a folder.

Use the arrows to step through changes. Select one item to skip straight to
changes to that item. Double-click a file to preview that version.

Choose *Restore* to recover the selection. Restoring a folder includes its
contents and leaves newer additions in place.

| What changed | What *Restore* does |
| --- | --- |
| You edited a file | Saves the old contents as a new version |
| You deleted an item | Moves it out of the Trash |
| You renamed or moved an item | Creates a copy in its original location and leaves the current item in place |

By default, Filgruvan keeps 50 versions per file and holds items in the Trash
for 30 days. Deleting a file in Finder moves it to the Trash on every device.
Deleting an item from the Trash removes it permanently.

If you use `rm` or *Delete Immediately*, look in the Trash on the web.
This includes new files and empty folders. In a shared space, members can
see who deleted each item. The Mac can offer to undo 500 or more recoverable
deletions after they happen. Emptying the Trash still removes items permanently.

For changes made before the server supported folder history, you can recover
older file contents, but Filgruvan has no record of moves or renames.
History shares the NAS with your files, so keep a separate backup.

## Troubleshooting

| Problem | What to do |
| --- | --- |
| A file won't sync | Open *Sync Status…* from the menu bar icon to review pending transfers, inspect errors and retry. |
| The NAS is offline | Work with files already on your Mac. The server can't open or save files until the NAS reconnects. Sync resumes automatically. |
| You suspect file damage | Run `filgruvan verify` to decrypt and check every file. |
| The master key may have leaked | Stop the server, run `filgruvan rotate-key`, restart the server and back up the new key offline. |
| A Mac is missing | End its session under *Signed-in devices*. Within a minute of coming online, the Mac removes downloaded files and keeps unsent changes in a separate folder. |
| Someone leaves | Disable their account in Pocket ID. Back-channel logout, or [provisioning](docs/sharing.md#names-and-changes-from-pocket-id), ends sessions soon when configured. Otherwise, sessions end within an hour. |

### Recover from a server disk failure

Follow the [server recovery procedure](docs/operations.md#restore-a-server).
Preserve unsent changes before reconnecting devices. Recovery requires the
matching master key, database backup and stored file objects. Verify the
restored data before resuming sync.

## Limitations

Photos and Final Cut libraries, similar libraries and virtual machines stay
local because syncing a partial update could corrupt them. Office lock files
and names ending in `.nosync` also stay local.

**Keep databases and Git repositories outside Filgruvan.** Filgruvan can't
identify them and may sync only part of a transaction. macOS also sends apps
and Xcode projects file by file, so another Mac can see an incomplete update.
Browsers can't upload packages. The *locked* flag doesn't sync.

The iPhone and iPad app signs in and puts your files in the Files app, where
*Copy Link* works. Sharing, versions and finding deleted files are on the web
there. While the app is closed, no notifications come and changes from other
devices can take a while to show.

On Linux, there are no marks in the file manager, notifications or choice of folders
yet, and files aren't downloaded on demand. Sharing and history are on the web
there. Mac tags stay as they are on the server but can't be seen.

Search finds words in PDF, Word, `.odt`, `.rtf`, plain text and Markdown files. Scans,
spreadsheets, slides and code are found by name ([more](docs/content-search.md)). On a server
that runs on a Mac, PDF, Word, `.odt` and `.rtf` files are too: only Linux has the locked-down
service that reads them.

Filgruvan runs one server at a time without failover. An office with many Macs can have
[a cache](docs/office-cache.md), so that a large file comes through its internet line once.
When a media player fetches a file in pieces, [the activity list](docs/audit.md)
records that once an hour.

The Mac that uploads a file makes the small picture of it. Images and PDFs of
up to 10 MB that came without one, such as from a browser, get theirs when Finder on
an editor's Mac first shows them. That Mac downloads the file for it, which the
activity list records.

## Development

The server lives in `server`, the web interface in `server/web`, the Linux client
in `linux` and the Mac, iPhone and iPad apps with their File Provider extensions
in `mac`.

| Command | Purpose |
| --- | --- |
| `make` | Build the project |
| `make dev` | Run locally on a Mac at <http://localhost:8443> with a stand-in for Pocket ID |
| `make test` | Run all tests |
| `make test-linux` | Run the Linux client's tests. On a Mac this leaves out the service, so run them on Linux too |
| `FILER_SEEDS=100-200 cargo test --test crash anything` | Try more random histories, from the `linux` directory |
| `cargo test --features openssl` | Exercise the Linux code on a Mac from the `server` directory |

To run a second development server, choose a separate data directory and
two consecutive ports. From `server`, run
`cargo run --example dev -- target/dev-second 8453` to use ports 8453 and 8454.

## License

Filgruvan is available under the [Apache License 2.0](LICENSE).
