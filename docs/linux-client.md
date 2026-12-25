# A Linux client

A study from 23 December 2026, at commit `f53ba01`: how Seafile and Nextcloud do it, and what Filgruvan should do. The first version was then built this way, in `linux/`. The [README](install.md#set-up-a-linux-computer) says how to use it, and the [last part](#what-was-built-and-tested) what was tested.

## Short answer

| Question | Answer |
|---|---|
| **Full copies or files on demand?** | **Full copies first.** Files on demand exist for Linux, but both projects that have them can lose or damage work that way today. Everything that full copies need is needed for the other as well |
| **What notices changes?** | The client looks through the whole folder. inotify only says when. Seafile and Nextcloud trust the messages, and miss changes |
| **What must it do better?** | Flush to disk before it trusts a file, replace files in one step, and ask before it passes on a great many deletions. Neither does all three, and people have lost files over each |
| **With a window or without?** | Without at first: a background service and a command. That serves desktops and servers alike. Both others started with the window, and people have asked for years for the rest |
| **Written in what?** | Rust, as a crate of its own in `linux/`, with the system's OpenSSL |

**Recommendation:** a first version that keeps `~/Filer` in sync both ways, as a systemd user service with a `filer` command. Then the desktop: marks in the file managers, notices, a choice of folders. Files on demand last, and only when they can be made safe.

**Decided** on 23 December 2026, as recommended: full copies first, in `~/Filer`. A command and a service first, tested on Ubuntu 24.04. A page on the server that shows a code, for computers without a browser.

### How sure this is

| Label | Meaning |
|---|---|
| **Read** | Found in source code, documentation or a manual page, linked here |
| **Reported** | Users say so in an issue or forum. Not checked here |
| **Inferred** | Follows from what was read. Not tried |
| **Tested** | Done here, on Linux |

Neither client was run. The versions read are Nextcloud desktop `a814f44` (35.2.0 alpha), [OpenVFS](https://github.com/opencloud-eu/openvfs) `74338e7`, Seafile `5826a13` and SeaDrive `ea3bda3`. What is said about Filgruvan itself was read in its code. [Edge cases](edge-cases.md) compares both on conflicts, names, links and attributes, and that isn't repeated here.

---

## How the others do it

### Full copies, or on demand

| | Seafile client | SeaDrive | Nextcloud | Nextcloud with virtual files |
|---|---|---|---|---|
| What is on disk | All of the libraries chosen | A FUSE drive at `~/SeaDrive`, with a cache of [10 GB](https://github.com/haiwen/seadrive-fuse/blob/ea3bda397614ea0de9ec50656ea47361550b2117/src/file-cache-mgr.c#L18-L19) | All of the folders chosen | Since 35.0 [a FUSE layer over the synced folder](https://github.com/nextcloud/desktop/pull/10635). Before, stand-ins named [`report.pdf.nextcloud`](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/src/libsync/vfs/suffix/vfs_suffix.cpp#L83-L111) |
| GNOME Files | [No marks](https://github.com/haiwen/seafile/issues/1233) | Marks, with a [separate extension](https://github.com/haiwen/seafile-user-manual/blob/82b0633d96baf6bb74be97af775fc0411bfc80c1/en/drive_client/drive_client_for_linux.md) | Marks, menu, a place in the sidebar | The same, but [can't copy a file that isn't here](https://github.com/nextcloud/desktop/issues/11451) |
| KDE Dolphin | No marks | [No marks](https://github.com/haiwen/seafile/issues/3082) | Marks and menu | The same |
| `ls` | Normal | Normal | Normal | Normal; with stand-ins the wrong name and size |
| `cat`, `cp`, `grep -r` | Normal | [Opening downloads all of it](https://github.com/haiwen/seadrive-fuse/blob/ea3bda397614ea0de9ec50656ea47361550b2117/src/file-cache-mgr.c#L1032-L1049); no data for 5 seconds is an error | Normal | [Waits for all of it](https://github.com/opencloud-eu/openvfs/blob/74338e7da317144cf531ee5ae0479fdb059d714f/src/openvfsfuse/openvfsfuse.cpp#L550-L630), up to 5 minutes |
| If the client dies | Files stay | ["Transport endpoint is not connected"](https://forum.seafile.com/t/13240) | Files stay | [Programs hang](https://github.com/nextcloud/desktop/issues/11411) |

All read, except for the last row, which is reported.

**Why not on demand first.** Linux has nothing like Apple's File Provider. What there is:

- **FUSE.** SeaDrive says that `fsync` worked [without having it](https://github.com/haiwen/seadrive-fuse/blob/ea3bda397614ea0de9ec50656ea47361550b2117/src/seadrive.c#L84-L107), and drops links with [a false success](https://github.com/haiwen/seadrive-fuse/blob/ea3bda397614ea0de9ec50656ea47361550b2117/src/fuse-ops.c#L1852-L1870). Browsing a folder [downloads what is in it](https://forum.seafile.com/t/21507). Nextcloud's new way has an open report of [half-downloaded files sent over good backups](https://github.com/nextcloud/desktop/issues/11792). OpenCloud, which wrote it, [took it out of its own standard builds](https://github.com/opencloud-eu/desktop/pull/1000) as experimental.
- **Stand-in files.** `cp`, `tar` and backups quietly copy the stand-in instead of the file (inferred).
- **The kernel itself.** Since 6.14 it can [ask a program for contents before a read](https://man7.org/linux/man-pages/man2/fanotify_mark.2.html). That is the clean way, and the closest to a Mac. It needs a helper that runs as root, and no project was found that plans it. Ubuntu 24.04 came with 6.8.

### Noticing changes

inotify needs a watch for each folder, isn't told what happens inside new ones until they are watched, drops messages when its queue is full, and [sees nothing of network drives or files changed through memory](https://man7.org/linux/man-pages/man7/inotify.7.html). fanotify can watch a whole disk, but [only for root](https://man7.org/linux/man-pages/man2/fanotify_init.2.html).

| | Seafile | Nextcloud |
|---|---|---|
| Queue full | Meant to scan everything, but [looks up the watch first and gives up](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/wt-monitor-linux.c#L465-L470) (read, effect inferred) | [Ignored](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/src/gui/folderwatcher_linux.cpp#L160-L166) |
| Out of watches | That part is no longer watched, while it [said "synchronized"](https://github.com/haiwen/seafile/issues/3042) | [Warns, then scans everything each time](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/src/gui/folderwatcher_linux.cpp#L72-L84) |
| Full scan | [Only at the start](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/wt-monitor-linux.c#L651-L652) | [With the next sync after an hour](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/src/gui/folder.cpp#L1221-L1250) |
| What makes a file changed | [Size and whole seconds](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/common/index/index.c#L442-L522). A second save within a second is [never sent](https://github.com/haiwen/seafile/issues/3126) | [Size and whole seconds](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/src/libsync/discovery.cpp#L1491) |
| Hard links | [Missed](https://github.com/haiwen/seafile/issues/2677), and with them parts of git repositories | Not looked into |

The limit on watches used to be 8,192. Newer kernels [allow up to 1,048,576](https://github.com/torvalds/linux/commit/92890123749bafc317bbfacbe0a62ce08d78efb7), depending on memory. All programs of a user share it, so [others stop working](https://forum.seafile.com/t/17927) if one takes them all.

### What each remembers

Both compare the disk and the server with a record of what was last in sync. Seafile keeps it like git, with an index and an object store. Nextcloud has [a database inside the synced folder](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/src/common/syncjournaldb.cpp#L86-L149), which gets copied along with it. If that is lost, files that are the same count as the same, others become conflicts, and deleted ones come back.

### Writing, moving, deleting

| | Seafile | Nextcloud |
|---|---|---|
| A download replaces a file | [Old one aside, new one in](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/common/fs-mgr.c#L257-L485): two steps | [Old one deleted, new one in](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/src/libsync/filesystem.cpp#L839-L861): two steps |
| Flushed to disk first | No | No. After a power cut [447 empty files replaced good ones](https://github.com/nextcloud/desktop/issues/10547) on a server, and in another case [files were deleted there](https://github.com/nextcloud/desktop/issues/9280) (reported) |
| A file that is still being written | Waits for 2 seconds of quiet | Waits 2 seconds, compares size and date after sending |
| A file that is moved | By [two messages in a row](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/wt-monitor-linux.c#L223-L310), else deleted and new | [By inode, size, date and checksum](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/src/libsync/discovery.cpp#L1673-L1729) |
| Many deletions | Asks [from 500 on](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/seafile-session.c#L424-L426), but [not without a window](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/app/seaf-cli#L408-L420) | Could ask from 100 on. [Off by default](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/src/libsync/configfile.cpp#L1295-L1299), and never without a window |
| Large files | Sent in blocks of about 8 MB, only those that are new | In parts, resumed where they were |

### Signing in and running

| | Seafile | Nextcloud |
|---|---|---|
| With a browser | Yes. Older servers get a built-in one, which [stays empty on some desktops](https://forum.seafile.com/t/23796) | Yes |
| Without one | Copy a token from the website | Password for apps, [only to sync once](https://github.com/nextcloud/desktop/issues/4192) |
| Where the secret is | [Plain, in a database](https://github.com/haiwen/seafile-client/blob/7b5a95acfbd1f7f1a9519341ba1b095fd974682e/src/account-mgr.cpp#L138-L150) | The desktop's keyring and nothing else. Without one, [sign in at every start](https://github.com/nextcloud/desktop/issues/2573). A locked one [counts as signed out](https://github.com/nextcloud/desktop/issues/1011) |
| systemd | None. People write their own | [There, but not used](https://github.com/nextcloud/desktop/blob/a814f4437e09188e49b323649c33786fa58cacba/systemd/nextcloud-desktop.service.in) |
| Icon in the bar | Needs an extension on GNOME. Some settings [were only there](https://forum.seafile.com/t/578) | [Missing on GNOME](https://github.com/nextcloud/desktop/issues/2597) |
| Official packages | [AppImage only](https://forum.seafile.com/t/22135) since 2024 | AppImage only |
| Trouble with those | Graphics on [Wayland](https://github.com/haiwen/seafile-client/issues/1704), updates by hand | [Lost the keyring](https://github.com/nextcloud/desktop/issues/7231) through a library it brought along |
| Flatpak, by others | Sees only `~/Seafile` | Sees all files, but has no marks in the file managers |

### What to learn from it

| Lesson | From |
|---|---|
| Never say "synced" about something that wasn't looked at | [Seafile](https://github.com/haiwen/seafile/issues/3042) |
| Messages say when to look, not what happened | Both |
| Aside, flush, check, swap, flush, and only then write it down | [Nextcloud](https://github.com/nextcloud/desktop/issues/10547) |
| An empty file with its old date after a crash is damage. Fetch it again | [Nextcloud](https://github.com/nextcloud/desktop/issues/10547) |
| Compare nanoseconds, the inode and the time of the last change of any kind | [Seafile](https://github.com/haiwen/seafile/issues/3126) |
| Ask about many deletions, above all where nobody is looking | Both |
| A folder that is suddenly empty may be a disk that wasn't mounted | Inferred for Seafile |
| The service first, the window later. Never rely on the icon ([ours](#the-drive-in-the-tray) is an extra) | [Nextcloud](https://github.com/nextcloud/desktop/issues/4192), [Seafile](https://forum.seafile.com/t/578) |
| Quit means quit | [Nextcloud](https://github.com/nextcloud/desktop/issues/7653) |
| Packages that the system updates, not only an AppImage | Both |

---

## The design

### What someone sees

```
filer sign-in files.example.com     opens the browser, then syncs to ~/Filer
filer status                        what is going on, and what needs a look
filer sign-out                      takes the files off this computer
```

- `~/Filer` holds *My Files*, the shared spaces and the shared folders, side by side as in Finder. They are ordinary files, so every program, `grep` and backup sees them.
- Two servers get two folders: `~/Filer` and `~/Filer - Example`, with the name that the second server gives its drive. They have nothing to do with each other.
- It runs as a systemd user service. Without systemd, `filer run` does the same in the foreground.

### Three records, compared

macOS remembers for the Mac what was last in sync. Here the client does, in one SQLite database per account under `~/.local/state/filer`:

| Record | What it says | Where it comes from |
|---|---|---|
| **Server** | What the server has | Listed once, then kept up by `/api/changes` |
| **Synced** | What was the same on both sides last, for each item: its ID, revision, hash, and how its file looked on disk (size, times, inode) | Written after each finished step |
| **Disk** | What is there now | Looked at each time, never stored |

A difference between *disk* and *synced* is a change made here. One between *server* and *synced* is a change made elsewhere. Both at once is a conflict. Nothing else is remembered, so there is nothing else to get wrong.

### Four rules that keep files safe

1. **What is only here is never replaced or removed.** A file goes, or gets new contents, only while it still is what was last in sync. Otherwise it is sent first.
2. **The disk is what counts, not the messages about it.** inotify only says *when* to look. The client then looks at the whole folder. A lost message, a full queue or a crash costs time, not files.
3. **Nothing half done is visible.** A download is written aside, checked against the server's hash, flushed to disk, and then takes its place in one step.
4. **Not being able to look is not the same as being empty.** If the folder isn't there, can't be read, or isn't the one that was set up (a disk that wasn't mounted), everything stops.

### One round

1. Ask the server what changed.
2. Look at the disk.
3. Send what changed in the folders: new ones, moves, new names, deletions.
4. Do here what changed there: the same, on disk.
5. Send and fetch contents, several at once.
6. Again, until there is nothing left to do.

Each step checks once more, right before it acts, that things are as it thinks. If not, it leaves it to the next round.

### Who wins

| Here | There | Result |
|---|---|---|
| Changed | Same | Sent, based on the revision that was changed |
| Same | Changed | Fetched |
| Changed | Changed | The server keeps both, as for Macs: theirs keeps the name, this one becomes *Plan (Ann Berg’s conflicted copy 2026-12-23)*. Same contents: no conflict |
| Changed | Deleted | The change wins, and the file comes back |
| Deleted | Changed | The change wins, and the file comes back here |
| Deleted | Same | Goes to the trash on the server |
| Same | Deleted | Removed here |
| New | New, same name | Same contents: one file. Otherwise the one here is renamed to a conflicted copy. Two folders become one |
| Moved | Moved | The one that reaches the server last counts, as in [sharing](sharing.md#renaming) |
| Something new in a folder | Folder deleted | The folder comes back with only the new things in it |
| Folder deleted | Something new or changed in it | The rest is deleted. The folder stays with what is new |

### The hard cases

| Case | What it does |
|---|---|
| A program is still writing | Waits until the file has been left alone for 2 seconds and nobody has it open for writing. The kernel answers the second with a [read lease](https://man7.org/linux/man-pages/man2/F_SETLEASE.2const.html), and holds up anyone who starts to write in the instant that a file is replaced |
| It changes while it is sent | Compared before and after reading. If it differs, the upload is thrown away and starts again |
| Editors that save to a new file and rename it | The place counts first, not the inode. So it stays the same item, with its history |
| Moves | Found by inode and creation time, when the old place is empty |
| A program writes on into a file that was just replaced | The old file is kept aside for a minute. If it changes there, it comes back as a conflicted copy |
| A crash or lost connection | Each step either happened or didn't. Large uploads and downloads go on where they were. A commit whose answer was lost is asked about again, and the server gives the same answer |
| Many deletions at once | From 500 files on, they wait until someone says `filer delete`, or `filer put-back` to fetch them again. The Mac asks afterwards; a computer that nobody looks at should ask before |
| Server restored from a backup | The first part of its change number is another one then. Files that it lost are sent again, and newer ones here replace older ones there |
| Session ended by the server | Files that are on the server are removed here. What was never sent goes to `~/Filer - Not Sent 2026-12-23` |
| `Readme` and `README` in one folder | Two files on Linux, one name to a Mac. The second stays here and `filer status` says so. It is never renamed by itself |
| Unicode | The server has one form of `é`, the disk may have the other. Both names are remembered, and none is changed |
| Names Linux can't have | Over 255 bytes: shortened here only. Names that aren't text: stay here, and are named in the status |
| Links | Synced as links, never followed. All file access goes folder by folder from the top and refuses links on the way |
| Permissions | Only *executable* syncs. A replaced file keeps the mode and `user.` attributes of the one before. Mac tags on the server stay as they are |
| Folders that may only be viewed | Read-only here, so adding, deleting, moving and replacing are refused at once. The client makes one writable for the moment in which it changes something there. A folder with something new in it that can't be sent stays writable until that is taken out |
| Files that may only be viewed | Read-only here, also inside packages. A package's own folders stay writable. If someone changes one anyway, it goes to *Recovered* in *My Files*, as on the Mac, and theirs is fetched again. What is there is writable. `filer status` names it for a week, or until it is moved or deleted, and doesn't count it as a problem |
| Packages | One item: sent, fetched and swapped as a whole. A new folder ending in `.rtfd`, `.pages`, `.numbers` or `.key` becomes one |
| Other disks, sockets, devices | Not synced. A disk mounted inside the folder is left alone |
| Lock files, `.nosync`, photo libraries, virtual machines | Stay here, by the same list as on the Mac |
| A disk that can't do all this | Refused at sign-in, with the reason: network drives, FAT, and others that can't swap two files in one step |

### Signing in

- **With a browser on the computer**, nothing changes on the server. The client opens `/auth/device`, and the answer comes back as `filgruvan://signed-in`, for which it registers itself.
- **Without one**, someone opens the address on another computer. That one can't open `filgruvan://`, or worse, has the Mac app that does. So the server got a small addition: with `&show=1` at the end of `/auth/device`, a page shows the code, to be typed in at the terminal. The code alone is worth nothing, as only the computer that asked can use it (PKCE), and it lasts ten minutes. What remains is someone who sends you *their* address and asks for the code. The page warns of that, and names the computer.
- **The session** is in a file that only its user can read, like an SSH key. The synced files lie next to it with the same protection. Desktop keyrings are missing on servers and often locked after an automatic login.

### Cryptography

The system's OpenSSL, linked dynamically and never bundled: TLS 1.3 with AES-GCM, and SHA-256 through EVP. Keys are agreed on with [X25519MLKEM768](encryption.md#quantum-computers) from OpenSSL 3.5 on, and otherwise with P-256 or P-384. In FIPS mode, OpenSSL is Canonical's validated module, as on the server, and only the two curves are used. This also means that a Flatpak, which brings its own OpenSSL, can't make that claim.

### A crate of its own

`linux/`, beside `server/` and `mac/`. The two share about 30 lines (the content hash, how names compare), which isn't worth tying their releases together. The tests do use the server: they run a real one in the same process, with the stand-in for Pocket ID, and cut its connections at will.

It also builds on a Mac, without inotify and leases, to work on. Only Linux is supported.

## First version, and later

| Step | What | Rough size, tests included |
|---|---|---|
| **1. First version** | All of the above: sync both ways, `sign-in`, `status`, `sign-out`, the service, an installer from source | 4,000–5,000 lines |
| **2. For everyday use** | A `.deb` for Ubuntu and Debian and an `.rpm` for Fedora ([built](linux-packages.md)). A choice of folders, which can follow *Keep Downloaded*. Desktop notices | 800 |
| **3. On the desktop** | Marks and menu in GNOME Files, Nemo and Dolphin (*Share with…*, *Copy Link*, *Timeline*), all through one socket of the service. A small window | 2,000 |
| **4. On demand** | The kernel's way, with a small helper that runs as root, once the systems in use have 6.14 or later. Studied anew then | Unknown |

**Not in the first version:** choosing folders, so all of it has to fit on the disk. Mac tags, small pictures, history and sharing stay on the web. Changed parts of a large file: all of it is sent, as from a Mac.

## What was built, and tested

The first step is done, in about 5,900 lines, and 2,000 more for tests: more than estimated, mostly for the order in which moves and names have to happen. All of this was **tested** on 23 December 2026 on Ubuntu 24.04 (ARM, kernel 6.8, ext4, OpenSSL 3.0.13), in a virtual machine, against a development server.

### Differences from the plan

| Planned | Built |
|---|---|
| Quiet for 2 seconds before a file is sent | The same, and signing out waits for it too |
| Many deletions: 500 files | The same. While they wait, everything else goes on. A yes is for as many as were shown |
| Two items that take each other's names, or a new one that needs a name which is about to be free | One gets another name for a moment. Without that, both sides waited for each other |
| Files with several names (hard links) | Each name is a file of its own on the server and on other computers |
| When the server ends the session, files go one by one | The same, but without a flush for each. 4,700 files took over two minutes otherwise, and now 4 seconds |
| *Moved* and *moved*: the last one counts | Except for two folders that each went into the other. There the server's order counts, and this computer takes its own move back |

### The drive in the tray

Added on 23 December 2026, with the same states as in [the Mac's menu bar](install.md#connect-another-server-or-account).

- **An extra.** The service starts it and never waits for it. Without D-Bus, it looks again each minute. Without a tray, it waits for one to come. `filer status` still says everything.
- **StatusNotifierItem**, with `zbus`, which is all Rust and needs no library of the system's. The menu only has the state in words, as GNOME shows neither an icon without a menu nor a tooltip.
- **Drawn here**, pixel by pixel. Apple's symbols may only be used on Apple's systems. Ten frames a second while something moves, and none otherwise or if the desktop wants no animations.
- **Tested** on Ubuntu 24.04 in GNOME Shell 46 without a screen, with its AppIndicator extension. Not on a real screen, and not in KDE or others.

### What was tried by hand, as a systemd service

| Tried | Result |
|---|---|
| Install, sign in with the code page, two computers of one person | Works. Without `sudo`, and `ldd` shows the system's OpenSSL |
| `/usr/share/doc`, 4,700 files, folders and links, with three `kill -9` in between | The same on both |
| `sed -i`, appending, saving through a new file, a hard link, `chmod +x` | On the other computer after 4 seconds |
| New contents with the same size and date | Noticed |
| A small git repository with `git gc` | The copy passes `git fsck`. That isn't a reason to sync one: two people at once would still break it |
| A queue for only 16 messages, and 1,000 new files | All there after 19 seconds |
| Only 20 folders may be watched | `filer status` says so. A change took 64 seconds |
| 1,001 deletions | Held. `filer put-back` brought all of them back |
| 600 deletions, and `filer delete` | Held, and then in the server's trash |
| A client from before the server's new rules for deleting | `filer status` shows that it has to be updated. Nothing was deleted |
| No server for a while, with changes on both sides | One conflicted copy, nothing lost |
| The server ends the session | After 4 seconds, only what was never sent was still there, in `~/Filer - Not Sent 2026-12-23` |
| Nothing to do for 10 seconds | No measurable work, 68 MB of memory |

### What the tests do

- **Both sides:** the cases in *Who wins* and *The hard cases*, against a real server in the same process.
- **Stopped at every step:** the same work again and again, stopped one step later each time, both before and after each change on the disk, in the records and on the server. Signing out is tested the same way.
- **Encrypted:** the same server with TLS. A certificate that nobody vouches for is refused, and so is one for another name.
- **Cut lines:** 30 MB through a connection that breaks every 7 or 14 MB. It goes on where it was.
- **Anything at any time:** two computers on which files, folders and packages are written, moved and deleted at random, while syncs are stopped and cut off. Each text is written only once, so at the end each can be accounted for. At the end 1,800 such histories passed, 600 of them never tried before.
- **Deleted and here again:** files that were moved over another, or away and back, just as the client was stopped.
- **The program itself:** signing in with a code and with a browser, `kill -9`, a folder that is missing, a session that the server ends, signing out.

### What the random test found

No other test had found these. Each has a test of its own now. The two that lost something turned up about once in 600 histories, so rarer ones may be left.

| Found | What happened | Now |
|---|---|---|
| A file is moved over another one, the client is stopped just after it told the server of the deletion, and the file is moved on | **The file was removed here.** It was still in the server's trash | What is deleted is let go of before the server hears of it |
| A save is cut off, the file goes away here, and much later it comes back from the server with other contents | **An older file was sent over the newer one.** The newer one was still among its versions | A save that is out of date isn't finished any more |
| The answer to a save gets lost, and someone else saves | The client held the older state for the present one, and never got the newer contents | It asks again |
| Two folders are moved into each other, one on each side | Both sides waited | The server's order counts |
| A file goes into a new folder that has the name which the file has on the other side | Both sides waited, without a word | The file lets go of its name for a moment |
| A file is deleted here while another one takes its place there | The deletion was never sent | It is sent |
| Two items have the same place for a moment | One could be taken for the other | The one whose file it is counts |

### Not tested

Other distributions, Intel processors, FIPS mode, a real desktop with its browser, btrfs and XFS, a real power cut, and more than about 6,000 files. The [packages](linux-packages.md) came later the same day, with the tests run on Fedora 45 too.
