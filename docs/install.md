# Installing Filgruvan

Start with the server, then connect each device to it. [The handbook](guide.md) tells people how to use it and [the operations guide](operations.md) how to run it.

## Set up a server

For an existing installation, read the [upgrade instructions](operations.md#upgrading-from-the-reviewed-build) before switching versions.

For AWS, give an agent with access to your account the
[AWS deployment guide](../deploy/aws/README.md).

Without a NAS, you can run both services on
[one rented server](../deploy/digitalocean/README.md).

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
`filgruvan` is the client, for computers that are to have the files. Until the
first release is there, take the package from the newest run of
[this workflow](https://github.com/twarge/filgruvan/actions/workflows/server.yml?query=branch%3Amain),
signed in to GitHub.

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
first. [How updates work](operations.md#updating-the-package).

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

In that directory, edit [`filgruvan.toml`](../server/filgruvan.example.toml)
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

### 7. Name the drive

People's computers call the drive with these files what the server says. At first
that comes from its address: `files.example.com` is *Example*. To choose another
name, open *Overview* as an administrator and use *Rename…* under *Drive*. It is
the same for everyone, and nobody can change it on their own device.

Devices take a new name when they next connect, or with a change some minutes later, once nothing is being
sent or fetched. Files, pending edits and Finder tags stay as they are. The drive's folder in
`~/Library/CloudStorage` is renamed too, so tell people whose scripts use its
path. A Mac that keeps Desktop and Documents in the drive keeps the old name. On
Linux, the name counts only when a second server is added, for its folder.

## Set up a Mac

1. With Xcode 27 or later, run `make app`, move Filgruvan.app to Applications and
   open it. On the Mac it is shown as *Filer*, also in Finder. The file keeps its name.
2. Enter the server address, sign in and click *Enable* when Finder prompts you.
3. Leave *Open at login* enabled so the app receives changes from other devices.

### Set up an iPhone or iPad

Build the *Mobile* scheme in Xcode 27 or later for iOS 18 or later. Sign in, then
open the Files app, tap *Browse* and *Filer*, and choose *Turn On* if iOS asks. It
asks this once. If *Filer* isn't under *Locations*, tap *⋯* and *Edit* there and
turn it on. When you sign out, files that never reached the server are copied to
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
Finder. Each server appears under [the name it gives its drive](#7-name-the-drive) and
syncs independently: `files.example.com` is *Example*, which Finder shows as
*Filer - Example*. With only one server, Finder just says *Filer*. If
one goes offline or signs you out, the others keep syncing. The circled X
signs out, which removes only that server's files from this Mac.

To pause a server without signing out, clear its checkbox under *Account…*, or
turn off its switch on an iPhone or iPad. Its drive stays where it is, with the
files that are already on the device. Nothing is synced until you turn it on
again, and changes made meanwhile are sent then.

With one server, the menu begins with its name, yours and how syncing is going.
The first two open the account window, and the third opens *Sync Status…*. With
several, each server has a submenu.

The drive in the menu bar stands for all of them together, and the menu says
which server it is about:

| The drive | What it means |
| --- | --- |
| With a red xmark | Something needs you: a server signed you out or is turned off in Finder, an item can't be synced, or a question waits |
| Above a line | Syncing. Dots that leave on the left are uploads, and dots that arrive from the right are downloads. Without dots, something is still waiting |
| Alone | A server can't be reached, or not yet |
| With a green checkmark | Everything is synced, on every server |

If several apply, the first one counts. With *Reduce Motion* on, nothing moves.

If a server ended your session, *Sign In…* beside it, or in the menu on a Mac,
goes straight to the browser. Signing back in to the same account preserves
local files and pending edits.
To use a different account on the same server, sign out of Pocket ID in your
browser first. Finder adds a separate location labelled with the user's name.

If two servers have the same name for their drive, the second one here goes by
its address.

**On a new device**, the servers that you use on your others are listed already,
with *Sign In…* beside each, which goes straight to the browser. They come by way
of your iCloud account, which gets the addresses and nothing else: no sign-in, no
name and no file. The cross takes a server off the list on all devices, but signs
nobody out. To keep a device out of this, turn off *Sync server addresses with
iCloud*. What it added before stays on the list until you take it off. Linux
computers don't take part.

### Keep Desktop and Documents in Filgruvan

On macOS 15 or later, a Mac can keep both folders in *My Files*. Allow it on
the server with `desktop_and_documents = "allow"` in `filgruvan.toml`, or with
`"suggest"` to have the app mention it once. Each person then turns on *Keep
Desktop and Documents here* under *Account…*, and macOS asks them to confirm.
It takes both folders or neither, and iCloud must not have them.

All Macs of one person share the same two folders. Move Git repositories and
databases elsewhere first, see [Limitations](features.md#limitations). While it is on, the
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
   Until the first release is there, take it from the newest run of
   [this workflow](https://github.com/twarge/filgruvan/actions/workflows/linux.yml?query=branch%3Amain),
   signed in to GitHub.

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

On a desktop with a tray, a drive there shows the same as
[on a Mac](#connect-another-server-or-account). Ubuntu and KDE have one. GNOME
elsewhere needs the *AppIndicator* extension. Everything works without it, too.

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
[How it works](linux-client.md) · [How the packages are made](linux-packages.md)
