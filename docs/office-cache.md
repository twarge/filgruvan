# A cache for an office

If many Macs in one office have the same files, each of them fetches every change over the internet by itself. A cache is a small program on one machine there. A large file then comes through the internet line once, and from the cache to each Mac.

**It isn't needed for documents.** Macs that have an older copy only fetch [what changed in it](peer-to-peer.md#fetching-only-what-changed), with or without a cache. A cache is worth it for files that are written anew each time, such as films, and for filling many new Macs.

| | |
|---|---|
| **What comes from it** | Files of 1 MB or more, also inside packages, and large new pieces of a changed file |
| **Who uses it** | Macs that reach the server from the same internet address as the cache. iPhones, Linux and browsers go to the server |
| **What it can read** | Nothing. It has the files as they are in the store, each encrypted with a key of its own. A Mac gets the key of a file from the server |
| **Who may have what** | The server decides, as always, and records each download with `through` and the cache's name |
| **If it is off or broken** | Macs get the rest from the server. They try the cache again after five minutes |
| **What it does to its disk** | Keeps to a size you set. What nobody has used for longest goes first. It needs no backup |

## Set it up

**1. On the server's website,** an administrator opens *Caches* and clicks *Add a cache*. That gives a line to copy, such as:

```
curl -fsSL https://files.example.com/cache/… | sh
```

**2. On the machine in the office,** paste it into a terminal. It installs the program, tells the server about it, and starts it. It runs whenever you are logged in there.

That is all. The cache shows up on the same page, and Macs in that office use it from the next time they connect.

- **The link works once, within an hour.** Open it in a browser to read the script first. That doesn't use it up.
- **Nobody types an address.** The server sees which one the office has when the cache contacts it, every five minutes over IPv4 and IPv6. If the office gets another address, or the machine does, the server knows within that time.
- **A cache that is silent for 15 minutes** isn't given to Macs, until it is back. The page then shows its last contact in red.

### What the machine needs

- To be **always on**, with a **cable**: a Mac with Apple silicon, or a Linux computer. Over Wi-Fi each file would cross the air twice. A Mac must not go to sleep. If its firewall is on, macOS may ask whether `filgruvan` may accept connections.
- `curl` and `openssl`, which Macs and most Linux systems have. No administrator's password.
- Best is **a network of its own**, such as a VLAN behind the office's router. Macs reach that without asking anyone. In the Macs' own network there are [two obstacles](#macos-and-the-local-network).

**The server must see the clients' addresses itself.** Behind a reverse proxy everyone seems to be in one place. If the proxy is on the server's machine, the server refuses a cache and says why. Another proxy it can't notice, and it would then give the cache to everyone.

### Where the program comes from

| The office's machine | |
|---|---|
| The same kind of system as the server | The server sends its own |
| Another kind | [The releases page](https://github.com/twarge/filgruvan/releases), from the release with the server's version. The script compares it with the release's checksums |
| There is no such release, or its Linux is older than Ubuntu 24.04 | Install it with [Cargo](https://rustup.rs), then paste the line. It uses a program that is there already, if that has the server's version |

With Cargo, a Mac needs Xcode, and Linux a C compiler and OpenSSL's development files (`libssl-dev` on Ubuntu):

```bash
cargo install --locked --git https://github.com/twarge/filgruvan filgruvan
```

### Later

The program is in `~/.local/bin`. If that isn't in your `PATH`, write it in front.

| | |
|---|---|
| Update it after the server | Get a new line and paste it. The cache keeps what it holds, and replaces its old entry |
| Restart it, for example after changing its settings in `~/.config/filgruvan/cache.toml` | `filgruvan cache --start` |
| End it, also for later logins | `filgruvan cache --stop` |
| Set it up from its own questions, with a choice of how much disk it may use (otherwise 50 GB) | `filgruvan cache` |
| See its log | `~/Library/Logs/filgruvan-cache.log`, or on Linux `journalctl --user -u filgruvan-cache` |

- **On Linux** it can run without anyone logged in: `loginctl enable-linger`.
- **FIPS:** the settings it makes require FIPS mode only if the machine is in it.
- **If Macs reach it at another address** than the machine's own, set `address` in its settings. macOS accepts such a certificate only for a number or a name that ends in `.local`.

**To remove it,** use `--stop`, and the trash button on the website's page. That alone is enough for it to get nothing more. Then delete `~/.local/bin/filgruvan`, `~/.config/filgruvan/cache*` and the copies in `~/Library/Caches/filgruvan`, or on Linux `~/.cache/filgruvan`.

**To see that it works,** remove the download of a file of more than 1 MB on two Macs and open it again. In the activity list, both downloads say `through` in their details. The *Caches* page says how much the cache holds.

## Run it as a service

This is for a machine that only does this. It runs from startup on, whoever is logged in, and needs an administrator there.

**1. Install the program.** It is the server's, with another command.

| On Ubuntu or Debian | On a Mac |
|---|---|
| `sudo apt install ./filgruvan-server_*.deb` | `make server && sudo deploy/mac/install.sh cache` |
| `sudo -u filgruvan cp /usr/share/filgruvan-server/cache.example.toml /etc/filgruvan/cache.toml` | It has made `/usr/local/etc/filgruvan/cache.toml` |

**2. Edit `cache.toml`.** Set the server's address and how much of the disk it may use. A machine that isn't in FIPS mode needs `require_fips = false`.

**3. Tell the server.** Click *Add a cache* on its website, and use only the link from the line. This also makes the cache's key and certificate:

```bash
sudo -u filgruvan filgruvan cache --join https://files.example.com/cache/…
```

On a Mac:

```bash
sudo -u _filgruvan filgruvan --config /usr/local/etc/filgruvan/cache.toml cache --join https://files.example.com/cache/…
```

**4. Start it:**

```bash
sudo systemctl enable --now filgruvan-cache
```

On a Mac:

```bash
sudo launchctl bootstrap system /Library/LaunchDaemons/com.twarge.filgruvan.cache.plist
```

Its log is in `sudo journalctl -u filgruvan-cache`, or on a Mac in `/usr/local/var/log/filgruvan-cache.log`. Once an hour it says how much it sent and how much came from the server.

## If the server's files are on a NAS in the office

Mount the NAS share on the cache's machine as well, **read-only**, and name it as `store` in `cache.toml`. The cache then reads files there. They no longer go out to the server and back, and it needs no copies. What it can't read there, it gets from the server.

## macOS and the local network

From macOS 15 on, programs need the user's permission to reach devices in the Mac's own network. What is behind a router isn't part of that.

- **Each Mac asks once** whether Filer may find devices on the local network. The app asks when it connects. If someone says no, their files come from the server.
- **macOS 27.2 can refuse it to the part of Filer that downloads,** even if the answer was yes. Others with such an extension [report this](peer-to-peer.md#what-macos-allows). Files then come from the server.

If the cache can't be behind a router, an administrator can exempt the office's network on each Mac. This holds for all programs there, and needs a restart:

```bash
sudo defaults write com.apple.network.local-network AllowedEthernetLocalNetworkAddresses -array "10.20.0.0/24"
```

```bash
sudo defaults write com.apple.network.local-network AllowedWiFiLocalNetworkAddresses -array "10.20.0.0/24"
```

## How it works

1. A Mac that needs a file asks the server for `/api/items/{id}/nearby`. The server checks that they may have it, records the download, and looks up the cache for the address the request came from. For IPv6, that is any address with the same first 56 bits. For a private IPv4 address, where the server is in the same network, it is the first 16.
2. It answers with the cache's address, the SHA-256 of its certificate, the key of that one file, and a ticket.
3. The Mac asks the cache for the parts, 4 MB each, and shows the ticket. The connection is TLS 1.3, and only that one certificate is accepted.
4. The cache shows the ticket to the server, which takes it once and within a minute, and checks again that they may have the file. It answers which file it is.
5. The cache sends what it has and fetches the rest. However many Macs wait for a part, it is fetched once.
6. The Mac decrypts each part, which fails if anything in it was changed, and compares the hash of the finished file with the server's.

The cache proves itself to the server with its key. It makes that itself when it joins, and the server only keeps a hash. It can only fetch what a Mac has asked it for in the last hour.

**Someone who breaks into the cache** gets encrypted files without keys, and sees which Macs fetch how much and when. With a Mac's key for a file they could read that one, but whoever has that key was given the file anyway. **When someone loses access,** they can't get new tickets. A download that has begun may still finish, as from the server.

**Someone who gets a link** before it is used can add a cache of their own. It would get the same encrypted files without keys, and only for Macs that come from the same internet address as it does. It shows up on the page and in the activity.

**Its cryptography** is the server's: the system's validated module on Ubuntu Pro in FIPS mode, and Apple's on a Mac.

## What was tested

On one Mac over its loopback, with 40 devices that fetch a new file of 100 MB at the same moment:

| | From the server | From an empty cache |
|---|---|---|
| Sent by the server | 4,000 MB | **100 MB** |
| The server's processor time | 3.9 s | 0.04 s |
| All done after | 0.6 s, without TLS | 4.0 s, with TLS |

The cache sent 1 GB a second and used 256 MB of memory. Automatic tests cover Macs without access, used and made-up tickets, a wrong certificate, a cache that fails on the way, damaged copies and a restart. They also cover joining, used and made-up links, a changed address, a cache that falls silent, and removing one.

The line from the website was tried on one Mac with a real server beside it: installing, joining, starting at once and stopping. So was a download that doesn't match its checksum.

**Not tested:** a real office network, two real addresses of an office over IPv4 and IPv6, macOS's question for the local network, a store mounted from a real NAS, the line on Linux, a program from the releases page (there is no release yet), the packages and the machine's services, and 40 real Macs.
