# Many Macs in one office, and syncing between them

A study from 24 December 2026, at commit `df32400`. **Since then steps 1 and 3 are built:** Macs fetch [only what changed](#fetching-only-what-changed), and there can be [a cache in the office](office-cache.md). Steps 0, 2 and 4 aren't done. "Now" below means before that.

The question: 40 Macs are in one office. Does a change to a file that all of them have downloaded cause a storm of downloads, and should they get it from each other?

## Short answer

| Question | Answer |
|---|---|
| **Is there a storm?** | **Yes.** Each Mac that has the file fetches all of it again, by itself, at about the same moment. A save of a 200 MB file brings 8 GB into the office |
| **Does it hurt?** | **Not for documents.** 40 copies of 5 MB take 16 seconds on a line of 100 Mbit/s. It does for files of a few hundred megabytes, for large files that are saved again and again, and for filling kept folders on many new Macs |
| **What is the bottleneck?** | **The office's internet line.** The server had no trouble with 40 readers |
| **Is peer to peer the answer?** | **Not first.** It is the most work, and on Wi-Fi it can be slower than the server is now, and macOS 27.2 often doesn't let the part of the app that downloads reach other Macs |

**Recommendation**, in this order:

1. **Fetch only what changed.** Macs have the old copy, and macOS has a call that offers it for this. In trials with made-up files, a change to one slide of a 38 MB presentation came down to 0.07 MB. It helps every Mac, also at home.
2. **Look in the audit log** for the storms that are left. It already has what is needed.
3. **If there are any, put a small cache in the office**, on a wired machine, best in a network of its own behind the router. It serves what step 1 can't help with, and new Macs.
4. **Peer to peer only if no such machine is possible**, and the Macs are on cables.

### How sure this is

| Label | Meaning |
|---|---|
| **Tested** | Done here, with the development server or a small program, on one Mac (M5, macOS 27.2.1), over its loopback |
| **Read** | Found in Apple's or a maker's documentation, the SDK's header files or Filgruvan's code |
| **Reported** | Someone else says so. Not checked here |
| **Reckoned** | Worked out from the numbers beside it, without losses |
| **Guessed** | Neither. Needs a trial |

---

## What happens now

| Step | | |
|---|---|---|
| Someone saves | The server tells all Macs through `GET /api/events`. 40 listeners heard of a change after 0.31 to 0.32 seconds | Tested |
| macOS asks what changed | For what is downloaded it then [fetches the new contents by itself](../mac/Sources/Files/FileItem.swift). Apple's header says of this policy: "Download remote content updates eagerly if this file is not dataless" | Read |
| Kept folders | The same, and at once | [Tested before](keep-downloaded.md#keeping-a-folder-downloaded) |
| Files that aren't downloaded | Nothing is fetched | Read |
| iPhones | They drop the old copy and fetch when it is opened | Read |
| Linux | [Fetches the whole file](../linux/src/transfer.rs) | Read |

**Is all of it fetched again?**

- **A file: yes.** macOS has a call that hands the extension the old copy, and the extension [has it](../mac/Sources/Files/FilesExtension.swift). For a file it makes no use of the copy, and `Server.download` gets everything.
- **A package: only the files in it that changed.** [Those that are the same](../mac/Sources/Shared/Package.swift) are copied from the old one, if macOS offers it. A changed file in it comes whole.
- **Uploads are the same.** Whoever saves sends the whole file. Only packages leave out what the server has.

### The load on the line

For 40 Macs that all have the file. Reckoned, with the whole line free for it.

| Case | Into the office | At 100 Mbit/s | At 1 Gbit/s |
|---|---|---|---|
| A 5 MB document | 0.2 GB | 16 seconds | 2 seconds |
| A 200 MB file | 8 GB | 11 minutes | 1 minute |
| A 500 MB package, 20 MB of it changed | 0.8 GB | 1 minute | 6 seconds |
| A 5 MB document, saved every 5 minutes for 8 hours | 19 GB | 5% of the line | 0.5% |
| A 200 MB file, saved every 5 minutes for 8 hours | 768 GB | **Never catches up:** it needs 213 Mbit/s | 21% of the line |
| 40 new Macs fill a kept folder of 20 GB | 800 GB | 18 hours | 2 hours |

While the line is full, everyone's calls and web pages suffer too. Amazon's price for outgoing traffic is about $0.09 per GB ([reported](https://www.digitalocean.com/resources/articles/aws-egress-costs)), so one save of the 200 MB file costs about 70 cents there.

**If the server is in the cloud and its files are on a NAS in the same office**, as in [the AWS guide](../deploy/aws/README.md), each file also goes *out* over the office's line to the server first, and then comes back 40 times. Linux keeps what it just read in memory, so that should be once and not 40 times, as long as the file fits (*guessed*).

### The load on the server

Tested with [content](../server/src/api/files.rs) of the development server, a release build without TLS. The readers threw away what they got.

| Readers | File | All done after | Processor time | Memory at most |
|---|---|---|---|---|
| 1 | 200 MB | 0.07 s | 0.07 s | 81 MB |
| 10 | 200 MB | 0.3 s | 1.8 s | 211 MB |
| 40 | 200 MB | 1.3 s | 7.4 s | 425 MB |
| 40 | 5 MB | 0.1 s | 0.1 s | 81 MB |
| 40, each at 2 MB/s | 200 MB | 96 s | 5.3 s | 405 MB |
| 40, a package of 500 small files | 20 KB each | 1.5 s | | |

- **Each reader has its own read and its own decryption.** Nothing is shared. Even so, 8 GB took 7 seconds of one core's time.
- **TLS encrypts all of it once more,** so expect about twice that, and more on a rented server's slower cores (*guessed*).
- **Memory:** a reader holds a part or two of 4 MB. 40 of them took some 200 to 350 MB.
- **The limit of 32** in [`io`](../server/src/app.rs) counts reads of one part, not downloads. The slowest of 40 waited 0.15 seconds for its first byte.
- **One weak spot, not tested:** a read has to be done within a minute, and waiting for one of the 32 places counts. A store behind a slow line could get there with 32 different parts of 4 MB at once: below about 20 Mbit/s.

---

## Cheaper than peer to peer

| Measure | Saves on the line | Costs | Effort | Verdict |
|---|---|---|---|---|
| **Fetch only the blocks that changed** | Most of it, for most kinds of files | Nothing for people. The server stores a small list for each file | 400–500 lines | **First** |
| The same with the server's 4 MB parts | Little for Office files, see below | The same | 250–300 lines | Too little |
| Large files wait until they are opened | All but the copies for those who open it | The file is gone from Macs without a connection. **It also throws away the old copy** that the first measure needs | 100–200 lines and a trial in Finder | Later, if at all |
| Start downloads after a random delay | **Nothing.** The same bytes, less at once | Macs have the old file for longer. Who edits it meanwhile makes a conflicted copy | 50 lines | No |
| Keep often-read parts in the server's memory | Nothing | Memory | 100–150 lines | No. Decryption isn't the problem |
| Have all who wait for a part share one read | Nothing. It takes the weak spot above away | Nothing | 60–80 lines | With step 1, if the store is behind a slow line |
| **A cache in the office** | 39 of 40 copies, whatever kind of file | A machine that is always on | 1,000–1,300 lines | **Third** |
| Apple's Content Caching | | | | Can't. [What it serves](https://support.apple.com/en-us/102860) is a fixed list of Apple's own: system updates, the App Store, iCloud and the like (*read*) |

### Fetching only what changed

How much of a changed file has to be fetched if one has the old one? Tested with made-up files of 38 to 42 MB, except for the last:

| Change | With whole parts of 4 MB | With blocks of 64 KB, found at any place |
|---|---|---|
| Presentation with pictures, text of one slide | **All of it** | 0.07 MB |
| The same, one picture of 2 MB added | **All of it** | 3.7 MB |
| Something added at the end (logs, some PDFs) | 0.2 MB | 0.2 MB |
| 20 small places all over (a database) | 29 MB | 1.4 MB |
| One place of 300 KB (a disk image) | 4.2 MB | 0.3 MB |
| 100 bytes put in near the start | 38 MB | 0.07 MB |
| Written anew (an exported film, an archive compressed as a whole) | All of it | All of it |
| 5 MB, only the end changed | 0.8 MB | 0.15 MB |

An Office file is a ZIP archive. A changed slide moves everything after it by a few bytes, and no 4 MB part is as it was. So the Mac has to look for blocks at *any* place in its old copy. That is what rsync does. Real files from Office, Adobe or CAD programs weren't tried.

How it works, also for each file in a package:

1. [The server](../server/src/blocks.rs) makes a list for a file of 1 MB or more: for every 64 KB a quick checksum and a SHA-256. That is under 0.1% of the file. It is made when it is first asked for, once however many ask, and stays with the object.
2. [The Mac](../mac/Sources/Shared/Blocks.swift) takes the list, slides along the old copy, and copies what it finds into a new file. It doesn't start from a clone, so nothing else of the old copy comes along.
3. It asks for the rest with `Range`. If someone saves in between, it notices by the `ETag`.
4. It compares the hash of the finished file with the one in the item. If that is wrong, or anything else fails, it fetches the whole file. So it does with a server that has no such lists.

To look through an old copy of 500 MB takes 0.7 seconds, or 1.2 if nothing in it is of use (*tested* on an M5). Eleven bytes put into the middle of it come down to one block of 64 KB.

The list says something about the contents, so it is given only to those who may read them. The audit log gets a `download`, with `part` set to `changes`.

**To check first:** that macOS offers the old copy for ordinary files. The header says that it "may", and [the documentation](https://developer.apple.com/documentation/fileprovider/nsfileproviderincrementalcontentfetching) names no limits. Someone on [Apple's forum](https://developer.apple.com/forums/thread/722134) got it to work (*reported*). Filgruvan's extension has the call, but nobody has looked at whether it is used. If it isn't, the extension can keep clones of its own, as [below](#who-has-a-copy).

### Letting large files wait

macOS 13 and later have the policy that iPhones use: `downloadLazilyAndEvictOnRemoteUpdate` (*read*). It could apply to files above a limit that aren't in a kept folder. An item doesn't know today whether a folder above it is kept, so the server would have to say. No word was found on what happens to a file that is open in an app when a new version comes, and it wasn't tried.

It is the best measure for large files that are always written anew, such as exported films, which mostly few people open. For others step 1 is better.

### A cache in the office

A small program on one machine with a cable: a Mac mini, a Linux box, or one that is there anyway. [How to set it up, and what was tested](office-cache.md).

1. A Mac asks the server for a file, as today. The server knows from the Mac's public address which office it is in, and whether that has a cache.
2. It answers with the cache's address, the SHA-256 of its certificate, a ticket, and the key of that one object.
3. The Mac gets the object from the cache, decrypts it and checks the hash.
4. The cache fetches what it doesn't have from the server, once, however many ask.

**It can hold files without being able to read them.** The store already keeps each object [encrypted under a key of its own](../server/src/store.rs), bound to its place and length. The cache takes that as it is. A stolen cache is worth nothing without the server. What is new is that a Mac is told the key of an object that it may read anyway.

**With the NAS in the same office, it needn't fetch anything.** It mounts the store read-only, and files no longer go out to the cloud and back. Where the store is set up like that, this is the largest gain of all.

If it doesn't answer within three seconds, or sends something wrong, the Mac goes to the server for five minutes.

---

## Peer to peer

### How others do it

| Product | How Macs or PCs find each other | Who may have what | Worth noting |
|---|---|---|---|
| [Dropbox LAN sync](https://dropbox.tech/infrastructure/inside-lan-sync) | Broadcasts on the local network, which say which shared folders a computer has, as numbers | A certificate for each shared folder, from the server. New ones when someone leaves | 4 MB blocks by SHA-256. **[Not supported](https://help.dropbox.com/sync/lan-sync-overview) in its File Provider app for Macs** |
| [Resilio](https://docs.resilio.com/content/getting-started/ports-protocols-port-forwarding/) | A tracker, multicast, or a fixed list | A key for each job | Doesn't need a server for the files |
| [Syncthing](https://docs.syncthing.net/specs/localdisco-v4.html) | Broadcasts every 30 to 60 seconds, with the device's identity | Certificates of the devices, accepted by hand | A listener [can tell who uses it](https://docs.syncthing.net/users/security.html) |
| [Delivery Optimization](https://learn.microsoft.com/en-us/windows/deployment/do/waas-delivery-optimization-reference) | **Microsoft's service tells them**, by public address | Contents are public. Hashes come from the service | Not below 50 MB, not from a battery, not over a VPN |
| [BranchCache](https://learn.microsoft.com/en-us/windows-server/networking/branchcache/branchcache) | Multicast, or a cache server in the office | The file server gives those who may read a file the hashes and a secret | Peers without the secret get what they can't read |
| [OneDrive](https://learn.microsoft.com/en-us/sharepoint/network-utilization-planning) | No peers found in its documentation | | Sends and fetches **only the changes of all kinds of files** |

All *read*, some through a tool that returns extracts. No File Provider app that syncs between Macs was found, nor a reason why Dropbox stopped. The two that come closest to an office's needs, Delivery Optimization and BranchCache, also offer a cache server.

### Is it faster?

Seconds until all 40 Macs have a 200 MB file. *Reckoned*, with 1 Gbit/s cables and an access point that manages 400 Mbit/s for all together:

| Internet line | Macs on | From the server, as now | From each other | From a cache on a cable |
|---|---|---|---|---|
| 100 Mbit/s | Cables | 640 s | **16 s** | 64 s |
| 100 Mbit/s | One access point | 640 s | 316 s | **160 s** |
| 300 Mbit/s | One access point | 213 s | **316 s, slower** | 160 s |
| 1 Gbit/s | Cables | 64 s | 3 s | 64 s |
| 1 Gbit/s | One access point | 160 s | **316 s, slower** | 160 s |

**On Wi-Fi each copy between two Macs crosses the air twice:** up to the access point and down again. The server's or a cache's copy crosses it once. So peers only help there if the internet line is slower than half of what the Wi-Fi manages. With several access points it depends on who is where.

The figures for peers are the best case, with every Mac passing parts on while it still receives. A real one will be a few times slower.

### What macOS allows

| Question | Answer | |
|---|---|---|
| Can the extension fetch from a machine on the same network? | **Often not, at present, even if the user allowed it for the app.** Nextcloud's extension, of the same kind, has [this trouble](https://github.com/nextcloud/desktop/issues/10996) with servers in the office, on macOS 15.8, 26.7, 27.0 and 27.2. Apple's support calls it [apparently a bug in macOS 27.2](https://developer.apple.com/forums/thread/855251). Some say that 27.3 mends it, others that it doesn't | Reported by many. Not tried here |
| Who listens? | **The menu bar app.** It runs all the time. Apple's staff say that macOS [ends an extension](https://developer.apple.com/forums/thread/756084) that has nothing to do. No word was found on whether one may listen | Reported |
| Does listening need a permission? | [No](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy). The app needs the [`network.server`](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.network.server) entitlement, which it doesn't have today | Read |
| And the Mac's firewall, if it is on? | It [can let signed programs through](https://support.apple.com/guide/mac-help/change-firewall-settings-on-mac-mh11783/mac) without asking. [A profile](https://github.com/apple/device-management/blob/release/mdm/profiles/com.apple.security.firewall.yaml) can set that, or name the app. If it blocks all incoming connections, a Mac can only take and not give | Read |
| Does fetching from another Mac need one? | **Yes, once on each Mac:** macOS asks whether Filer may connect to devices on the local network | Read |
| Who sees that question? | The app and its extension share the answer. An extension may be refused without anyone being asked, so the app has to connect first, while someone is there to answer | Read, but not for this kind of extension |
| Can an administrator answer it for 40 Macs? | **Not silently.** No profile has a setting for it. From macOS 27 on, device management can [suggest the answer](https://github.com/apple/device-management/blob/release/declarative/declarations/configurations/app.settings.yaml) for supervised Macs. Each person still sees one question, with the organization's reason, and can say *Not Now* | Read |
| Any other way? | From macOS 15.5 on, root can [name networks](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy) that count as not local, followed by a restart. It then holds for *all* programs on that Mac. Device management that runs scripts could set it. One user of Nextcloud says that it also helped the extension | Read, and the last part reported |
| Does a cache need the permission too? | On the same network, yes. **Behind a router, such as in a VLAN of its own, no:** only what is reached directly is local. The trouble with extensions shouldn't apply there either | Read. The rest follows from it |

**So the extension can't be counted on to reach a neighbour.** The app would have to fetch for it and pass the file on through the folder they share. That is why step 4 is larger than it looks. Even a Filgruvan *server* with an address in the office's own network could meet this trouble.

### Who has a copy?

The app could read files in Finder's Filer folder without setting off downloads: Apple [documents a way](https://developer.apple.com/documentation/fileprovider/nsfileprovidermanager/getuservisibleurl(for:completionhandler:)) (*read*). **It isn't needed.** The extension has every file in its hands once: when it hands a download to macOS, and when it uploads. It can keep a clone in the folder that it shares with the app.

- A clone of 200 MB took 0.3 ms and no space, and could still be read after the original was gone (*tested*).
- It begins to take space when macOS replaces or removes its own copy. So clones need a limit, such as 3 days and 5 GB, and only for files above some size.
- **The Mac that saved the file has the first copy.** The others needn't wait for any to come from the server.

### Keeping it safe

Tried with [Network framework](https://developer.apple.com/documentation/network), one program as both Macs, over loopback only:

| What | Result |
|---|---|
| A certificate made in memory, without a keychain or an authority, and accepted by its SHA-256 | Works |
| The connection | TLS 1.3 with AES-256-GCM, all by macOS |
| 200 MB in parts of 4 MB, each checked against its hash | 1.0 GB/s with one connection, 1.7 GB/s with four |
| One wrong bit in each part | All 10 parts refused |
| A ticket used twice, a made-up one, one used after access ended | Refused |
| Another Mac at that address | Refused before anything is sent |

**The server introduces the Macs to each other**, as Delivery Optimization does. Nothing is broadcast, and Bonjour isn't used. Each Mac tells the server its address, port and the hash of its certificate, over its signed-in connection. Then others on the network see that two Macs talk, and how much, but no names, hashes or who has what.

| Way to say "this Mac may have it" | Good | Bad |
|---|---|---|
| **A random ticket that the giving Mac shows to the server** | The server decides at that moment, and knows that it was used. No new cryptography | One small request for each transfer. Without the server nothing works, but then nobody hears of a change either |
| A ticket that the server signs, for a minute | No request. ECDSA from the system's module | Works until it runs out, also if access ended. Has to be marked as used by each Mac |
| Certificates for each shared folder, as Dropbox | No tickets | New ones for everyone whenever access changes. It can't say who took which file |

The first is recommended. The ticket is for one Mac, one object and one giver. The Mac that asks also gets the list of hashes from the server, never from the other Mac.

**Encryption by the server's rules:** contents only pass between two Macs, so the server's FIPS mode isn't involved. The Macs use only what macOS has. Whether that is a *validated* module depends on [the version of macOS](../README.md#encryption-and-fips-coverage), as for everything else on a Mac.

**The audit log:** the server writes the `download` when it gives out the ticket, before the first byte, as now. New is `through` with the giver's session or the cache. As now, an entry doesn't prove that all of it arrived.

### Who goes first?

The server has to hold a short list in memory: who has or is fetching which object, by public address.

| Situation | What happens |
|---|---|
| The Mac that saved it is in the office | The first askers are sent to it |
| It isn't, or it is asleep | Two Macs get the file from the server |
| The others | They are sent to a Mac that has it, or has part of it. Each gives to two at a time |
| None is free | "Ask again in 2 seconds". After 10 seconds without a place, the server gives it |
| Someone has just clicked on the file | macOS says with some requests that they aren't its own idea, but [not reliably](keep-downloaded.md#noticing-changes-made-in-finder). So nobody may wait for long |
| The giver sleeps, leaves or is slow | No new part within 2 seconds, or slower than the server was: the rest comes from elsewhere. Finished parts stay |
| The Wi-Fi keeps devices apart, as guest networks do | The first try fails, and the Mac stops trying on that network for a day |
| A giver on a battery, on a phone's hotspot or a VPN | Isn't asked |
| A small file | Below 10 MB the server is as quick |

All *guessed*. The numbers would come from trials.

---

## Steps

Lines are estimates, tests included.

| Step | What | Size | What a person has to do |
|---|---|---|---|
| **0. Check** | Does macOS offer the old copy of an ordinary file? With the test app that has its own identifiers | none in Filgruvan | One click on *Enable* in Finder |
| **1. Only what changed** | List of blocks on the server, matching on the Mac, whole file if in doubt | 400–500 | Try it with real files from the office's own programs |
| **2. Look** | A script that reads the audit log: files that 10 or more devices fetched within 10 minutes, with their sizes | 50 | Run it after a few weeks |
| **3. A cache in the office** | The program, tickets, keys, choosing it by public address, falling back, `through` in the audit log | 1,000–1,300 | Provide a machine with a cable, in a VLAN of its own. Otherwise try first whether the extension reaches it |
| **4. Peer to peer** | Clones, the app that gives and also fetches for the extension, the list on the server, waiting and changing givers, a question on each Mac | 2,500–3,000, and long trials with real Macs | Answer the question on 40 Macs, or change a setting on each as root |

- **Step 1 can go out alone** and helps even one person with a slow line. The same list can later spare *uploads*, and serve the Linux client.
- **Step 3 needs step 1 less than one would think:** new Macs have no old copy. If 40 of them are about to be set up, it could come first. Without it, sign them in a few at a time, or over a weekend.
- **Step 4 uses the tickets, the waiting and the audit log of step 3.** Nothing of step 3 would be lost.

**Until then:** keep only what is needed under *Keep Downloaded*, and leave large files that change often out of it. A file that was opened once stays downloaded too, until macOS needs the space or someone chooses *Remove Download*.

## What is still open

1. **Step 0.** Step 1 is built, but of no use for ordinary files if macOS doesn't offer the old copy. Then it takes clones of our own.
2. **Real files.** How little changes when Word, Keynote, Photoshop or a CAD program saves.
3. **How macOS spreads its downloads** with 40 real Macs. One was measured before, and began at once.
4. **A slow store** with many readers.
5. **For steps 3 and 4:** whether the extension reaches another machine in the office, on macOS 27.3 and after a restart. And whether a menu bar app gets macOS's question at all. Nothing was tried on a real network, as it would have asked on the user's Mac.
6. **For step 4:** the trial above ran without the App Sandbox, which the real app has.

## Limits of this study

- One Mac. The 40 clients were 40 programs on it, without a real network, TLS or File Provider.
- The server used Apple's cryptography, not OpenSSL in FIPS mode.
- The live servers weren't touched, and nobody measured the office's line, its Wi-Fi or how large its files are. **Those three numbers decide whether step 3 is worth it.**
