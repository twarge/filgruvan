# Filgruvan

Your own Dropbox: files that live in Finder on your Macs and on the web, kept
encrypted on a UniFi NAS by a server you run on a Mac or on Linux.

- **In Finder.** A File Provider driver, the same mechanism iCloud Drive uses.
  Files download when opened, uploads show their progress, tags and the Trash
  sync, and two people saving at once never lose either version. A document that
  is really a folder, such as an `.rtfd` or an app, syncs whole or not at all.
- **Back in time.** Every folder can be seen as it was at an earlier moment, and
  anything brought back from there, much like in Time Machine.
- **On the web.** Browse, upload, preview, share, restore old versions. For
  administrators: people, shared spaces, limits, devices, activity, and the
  state of storage, encryption and backups.
- **Signing in** is by passkey through [Pocket ID](https://pocket-id.org).
  Filgruvan has no passwords of its own, and no public links.
- **On the NAS** there are only encrypted files with random names.

```
  Finder ── Filgruvan.app ─┐                        ┌─ database, master key (local disk)
                           ├─ TLS 1.3 ── server ────┤
  Browser ─────────────────┘                │       └─ encrypted files, backups (UniFi NAS)
                                        Pocket ID
```

## How it is encrypted, and what FIPS covers

Every file has its own AES-256-GCM key, wrapped with AES Key Wrap by a master
key. Connections are TLS 1.3 with AES-GCM on P-256 or P-384, and nothing else.

The server encrypts, not the Macs. The NAS, and anyone who steals it, sees
nothing. The server, and whoever controls it, can read the files. That is what
makes the web interface, sharing and previews possible, but it is not
end-to-end encryption.

All of Filgruvan's cryptography is done by the operating system's module.
Whether that counts as *FIPS 140-3 validated* depends on the version:

| Where | Module | Certificate |
| --- | --- | --- |
| Ubuntu Pro 24.04 | OpenSSL 3.0.13, FIPS mode | [#5115](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5115) |
| Ubuntu Pro 22.04 | OpenSSL 3.0.2, FIPS mode | [#4794](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/4794) |
| macOS 15, Apple silicon | Apple corecrypto, user space | [#5184](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5184) |
| macOS 26 | Apple corecrypto | [in review](https://csrc.nist.gov/projects/cryptographic-module-validation-program/modules-in-process/modules-in-process-list) |
| macOS 27 | Apple corecrypto | none listed as of December 2026 |

Things to know if an auditor will ask:

- **A certificate names an exact build and hardware.** Ubuntu's `fips-updates`
  adds security fixes to the certified build, which Canonical recommends, but
  it is then not the very build that was tested. Ask your assessor which of the
  two they want.
  The Overview page says which of these is the case on your server.
- **The Macs count too.** They hold the TLS connection's other end, and the
  downloaded files, which FileVault protects.
- **Pocket ID and browsers bring their own cryptography**, which isn't covered
  here. They see sign-ins, and in a browser the files someone opens.
- Using a validated module isn't the same as being certified as a product.

## Set up a server

To run it on AWS, hand [these instructions](deploy/aws/README.md) to an agent
with access to your account.

Without a NAS, both services fit on [one small rented server](deploy/digitalocean/README.md).

You need a host name for the server and one for Pocket ID (they can be the
same machine), and a certificate for each that your Macs trust.

**1. The NAS.** In UniFi Drive, make a shared drive called `filgruvan`, turn on
NFS under *Settings › Services*, and allow the server's address. Choose the
squash mode *Collaborative*. Take snapshots of the drive if you can: they also
protect against a mistake by the server itself.

**2. Pocket ID.** Copy `deploy/pocket-id`, fill in `.env`, and put the
certificate in `tls/`. On Linux, make `data/` and `tls/` belong to user 65532,
which its container runs as. Run `docker compose up -d` and open
`https://id.example.com:1411` at once: the first visitor becomes the
administrator. Then:

- Make the groups `filgruvan-users` and `filgruvan-admins`, and put yourself
  in both.
- Add an OIDC client, not public, with the callback URL
  `https://files.example.com/auth/callback` and the back-channel logout URL
  `https://files.example.com/auth/backchannel-logout`.
- Keep its client ID and secret for step 4.

**3a. On Ubuntu Pro 24.04.** Turn on FIPS mode first. It replaces the kernel
and OpenSSL, so do it on a fresh machine.

```bash
sudo pro enable fips-updates && sudo reboot
```

Afterwards `/proc/sys/crypto/fips_enabled` contains `1`. Mount the NAS with a
line like this in `/etc/fstab`:

```
192.168.1.20:/var/nfs/shared/filgruvan /mnt/filgruvan nfs softerr,timeo=100,retrans=3,noatime,nosuid,nodev,_netdev,nofail,retry=10000,x-systemd.mount-timeout=infinity,x-systemd.before=filgruvan.service 0 0
```

The last three options have the server wait for the NAS when the machine starts.
Then build and install, with [Rust](https://rustup.rs):

```bash
sudo apt install build-essential pkg-config libssl-dev nfs-common
```
```bash
make server && sudo deploy/linux/install.sh
```

**3b. On a Mac** with Xcode and Rust. The installer also mounts the NAS at
every start.

```bash
make server && sudo deploy/mac/install.sh 192.168.1.20:/var/nfs/shared/filgruvan
```

**4. Settings.** They are in `/etc/filgruvan` on Linux and in
`/usr/local/etc/filgruvan` on a Mac; the server's account is `filgruvan` or
`_filgruvan`. Edit `filgruvan.toml` there, put the client secret in
`pocket-id.key` and the certificate in `tls/`, all owned by that account and
readable by nobody else. A renewed certificate is picked up without a restart.
On Linux:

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

**5. Copy the master key** (`master.key`) somewhere safe, offline, and not on
the NAS. **Without it nobody can ever read the files again**, backups included.

## Set up a Mac

Build the app with `make app`, move it to Applications and open it. Type the
server's address, sign in, and click *Enable* when Finder asks. Leave *Open at
login* on: the app is what hears that something changed elsewhere.

**Several servers.** One Mac can be signed in to any number at once, say one for
work and one at home. Choose *Account…* from the menu bar icon, then *Add
Server…*, and click *Enable* in Finder once more. Each server has a place of its
own in Finder, named after its address, and they know nothing of each other: one
that is away or signs you out doesn't hold up the rest. The icon warns if any of
them needs you, and the menu says which. *Sign Out…* takes only that server's
files off the Mac.

Signing in again as the same person on the same server keeps the files and any
changes still waiting. Someone else on the same server is another account, with
a place beside the first and their name in it. The browser remembers who signed
in last, so sign out of Pocket ID there first.

## Going back in time

Right-click something of Filgruvan's in Finder and choose *Browse History…*, or
choose it from the menu bar icon. The arrows go from one change to the next; with
one item chosen, to where that item was different. A double-click looks at a file
as it was. *Restore* brings back what is chosen, a folder with all that was in it.
On the web, it's the clock above a folder.

Restoring loses nothing. A changed file gets its old contents as a new version, a
deleted one leaves the Trash, and of one that has moved elsewhere a copy appears
in the old place. What was added since stays.

History goes back as far as its contents are kept: the last 50 versions of a file,
and 30 days for something in the Trash. What was deleted for good isn't in it. Of
the time before a server had this feature, it knows files' old contents, but not
what had been moved or renamed.

This isn't a backup of its own: it is on the same NAS as the files.

## When something goes wrong

| | |
| --- | --- |
| A file doesn’t sync | Choose *Sync Status…* from the menu bar icon. It lists what is still to be synced, says what is wrong, and can try again. |
| The NAS is away | Files can't be opened or saved until it is back; Macs keep working with what they have and catch up. Nothing needs a restart. |
| The server's disk died | Install again with the same settings and your copy of the master key, then `filgruvan restore`. Everything up to the last hourly backup is there. Macs send what they have that is newer, and keep both where a file differs; something deleted since the backup comes back. A Mac does the folders you open at once and the others when macOS finds the time. |
| Is everything intact? | `filgruvan verify` decrypts every file. |
| The master key may have leaked | Stop the server, `filgruvan rotate-key`, start it, and copy the new key. |
| A Mac is lost | End its session under *Signed-in devices*. Its downloaded files go within a minute of it being online. Changes it never got to send stay, in a folder of their own. |
| Someone leaves | Disable them in Pocket ID. Their sessions end at once if the back-channel logout URL is set, or else within the hour. |

Deleting in Finder moves a file to the Trash, on every device, for 30 days.
Deleting it from there is for good. What is deleted past the Trash, with `rm` or
*Delete Immediately*, still waits 30 days in the Trash on the web, unless it was
less than ten minutes old. There, everyone in a shared space sees what was
deleted and by whom. After 500 files or more at once, the Mac asks whether that
was meant, and can put them back.

## What it leaves out

Photos, Final Cut and similar libraries and virtual machines stay on the Mac
they are on: their app keeps changing them, and half a change ruins them. So do
Office's lock files and anything ending in `.nosync`. **Keep databases and git
repositories elsewhere, too.** Filgruvan can't recognise them, syncs them file by
file, and that can damage them. macOS also hands over apps and Xcode projects
file by file, so another Mac can see one half changed. A browser can't upload a
package, and *locked* isn't kept.

There is no iPhone app, and no search inside documents. One server runs at a time: there is no failover.
The activity list notes whole downloads, not the parts of a large file that a
player skips to.

## Working on it

`make dev` runs everything on this Mac at <http://localhost:8443> with a
stand-in for Pocket ID, `make test` runs all tests, and `make` alone builds.
For a second server beside it, name a folder and a port, of which it also takes
the next: `cargo run --example dev -- target/dev-second 8453` in `server`.
On a Mac, `cargo test --features openssl` tests the Linux code. The server is
in `server`, its web pages in `server/web`, and the app and driver in `mac`.
