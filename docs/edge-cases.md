# Edge cases of file sync

A study from 22 December 2026, at commit `af6206a`, and what was done about it since.

## What was fixed

Everything below this section describes Filgruvan **before** the fixes; links to its code point at lines that have moved since. Packages follow [design B](#packages-recommended-design).

**Tested in a live Finder location** on macOS 27.2.1, with a test app that has Filgruvan's own extension code and a development server. See [what that showed](#the-live-test).

| Gap | Now | What remains |
|---|---|---|
| 1 Packages stored empty | One item, saved and opened whole or not at all | Empty folders from before stay; the Mac that has the contents must send them again |
| 2 Half old, half new | Fixed for what macOS hands over as a package, such as `.rtfd`, `.pages` and `.framework` | **`.app`, `.xcodeproj` and unknown endings still go file by file.** macOS decides that |
| 3 Deleting a folder takes others' work | Goes to the Trash on the web for 30 days. Nobody deletes for good what someone else threw away | Immediate deletes of new files and empty folders also go to the web Trash. Someone who empties the Trash deletes what others had put in that folder too |
| 4 Saving something trashed | Comes back, to the nearest folder that still exists | |
| 5 Same size and date | Compared by SHA-256 | When macOS builds its records again, tags and permissions are the server's, also if they were just changed on this Mac |
| 6 Lost answer | Replay identifies the original contents and requests a refresh if a newer save won | Older receipts without a recorded revision can require a retry |
| 7 Resource forks | Kept | Not in `.zip` downloads |
| 8 Details lost in copies and versions | Kept with each version | Restoring a folder still leaves what was added since |
| 9 Save and rename at once | Decided together | |
| 10 Symbolic links | Kept as links, never followed | |
| 11 Live databases | Known libraries and virtual machines stay on the Mac, and Finder says so | Other databases and git repositories aren't recognised; the README warns |
| 12 Trash in shared spaces | Everyone sees it on the web, and who deleted it | In Finder, each sees only their own |
| 13 Moves that form a cycle | The Mac puts the folder back where it really is | |
| 14, 15 Long names, `ß` and `SS` | As on the Mac | |
| 16 Read-only | Kept | "Locked" isn't possible |
| 17 Slow comparing | Names are looked up directly | |
| 18 Mass deletes | From 500 files on, the Mac asks *afterwards* and can put them back | |
| 19 Ignore list | Office and LibreOffice lock files, `.nosync`, `.DS_Store`, temporary save folders | Not adjustable |
| 20 Aliases | Come back as aliases | |

### The live test

Done on 22 December 2026. All of this is *tested*, unless it says otherwise.

| Question | Answer |
|---|---|
| Are packages handed over whole? | `.rtfd`, `.pages` and `.framework`: yes. `.app` and `.xcodeproj`: no, also not when marked as a bundle. An unknown ending makes an ordinary folder |
| Is a folder accepted as a download? | Yes, and it comes back the same: executable bits, attributes, resource forks, empty folders |
| Does a new version replace the old at once? | Yes. In 21 replacements of a package of 202 files, whoever held on to the folder never saw a mix. Reading as macOS asks of apps always gave a whole one. A program that looks up each file by its path can catch some of both |
| And while an app has it open? | It is replaced all the same. The open file still reads as before, but the old folder is emptied |
| How do saves arrive? | Exchanging the package, and `FileWrapper` as `NSDocument` uses it: as one change. A program that writes the files in it one by one, 1.5 seconds apart, makes one half version in between. *Not tested* with TextEdit, Pages and Keynote themselves |
| Two people save at once? | Two whole packages |

It also found these, which no test without Finder could:

| Found | Now |
|---|---|
| Whatever was put at the top of a space left the space itself with an error in Finder, as macOS sends its new date and the server refused | The date is left out. Other refused changes of details are put back |
| **A folder deleted by someone else, or on another Mac, never quite went away.** macOS waits until it hears of the deletion of each thing in it, and asks about each. The server named only the folder, and said that the rest was still there. Losing access to a space had the same gap | All is named, the contents first, and the answers agree. Losing a space is only tested on the server |
| Files in a downloaded package looked changed, as macOS puts `com.apple.quarantine` on them | Left out |

Limits that come from macOS:

- "Remove Download" fails for a package with a symbolic link in it: "in use by an application".
- A program inside a downloaded package, such as one in a `.framework`, can't be run, as the extension that wrote it is sandboxed. Apps go file by file, and one that was downloaded again ran, with its signature intact.

## The main points of the study

1. **Packages probably don't reach the server at all.** macOS hands over a document that is really a folder (`.rtfd`, some Pages and Keynote files, `.app`) as *one* item. Filgruvan's Mac extension then makes an empty folder on the server and reports success. The Mac believes the package is synced, so "Remove Download" or signing out may discard the only copy. [Details](#1-packages-are-stored-as-empty-folders)
2. **Packages that do arrive file by file are never all or nothing.** Other Macs see half a save, and two people's edits end up mixed in one package.
3. **"Delete Immediately" on a folder also deletes what others just put in it**, without asking and past the Trash.
4. **Several paths lose data quietly:** a save to a file someone else trashed, two different files of the same size and date, and resource forks.
5. **The executable bit, tags and attributes are lost** in conflict copies, and when an old version is restored.

**Recommendation for packages:** make a package one item with one revision. Its contents are a list of files, the *manifest*. The server switches to a new manifest in one database transaction, once every file has arrived. A small edit to a large package then sends only the files that changed. Until that is built, Filgruvan should refuse packages visibly rather than accept them empty.

### What was tested, and what wasn't

| Label | Meaning |
|---|---|
| **Tested** | Run against the development server. The Mac side was Filgruvan's real extension code, called by a small test program the way macOS would call it. |
| **Read** | Found by reading Filgruvan's code. Not run. |
| **Reported** | Another project or a document says so. Not checked here. |

**When this was written, nothing had been tested inside a live Finder location.** That came [later](#the-live-test), and agrees with it: macOS hands packages over whole.

**You can check finding 1 in a minute:** put a *copy* of an `.rtfd` document in Filgruvan, wait until it shows as synced, and open it in the web interface. If the folder is empty, it is confirmed.

---

## Comparison

### Packages

| System | What it does with a package | All or nothing? |
|---|---|---|
| **Filgruvan** | Makes an empty folder, or syncs file by file if macOS doesn't recognise the package | No |
| Dropbox | [One file since its move to File Provider](https://help.dropbox.com/installs/macos-support-for-expected-changes); downloads from the web [unpack as `.tar`](https://help.dropbox.com/create-upload/package-files) | Yes, as one file. Computers without the new app don't see it |
| OneDrive | [One file with a hidden `.pkgf` ending](https://techcommunity.microsoft.com/blog/onedriveblog/inside-the-new-files-on-demand-experience-on-macos/3058922), because links and attributes inside got damaged before | Yes, as one file. Older apps can't read it |
| iCloud Drive | [One document, of which only changed parts are sent](https://developer.apple.com/library/archive/documentation/General/Conceptual/iCloudDesignGuide/Chapters/DesigningForDocumentsIniCloud.html); [conflicts concern the whole package](https://developer.apple.com/library/archive/technotes/tn2336/_index.html) | Meant to be. Both documents are older than today's iCloud Drive |
| Google Drive | Nothing official found. Scrivener's makers [strongly advise against it](https://scrivener.tenderapp.com/help/kb/cloud-syncing/google-drive-advisory) | Unknown |
| Nextcloud | [Refuses packages since 34.0.0](https://github.com/nextcloud/desktop/pull/9971), because file-by-file sync left them incomplete. A [draft](https://github.com/nextcloud/desktop/pull/11615) uploads aside first, then places the files | Almost, in the draft: placing is still file by file |
| Seafile | Ordinary folder. [One commit is a snapshot of the library](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/repo-mgr.c#L4567-L4595), after [2 seconds of quiet](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/sync-mgr.c#L1141-L1169) | On the server, unless [about 100 MB of new content splits it](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/repo-mgr.c#L3026-L3045). [Not on the receiving disk](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/repo-mgr.c#L6607-L6950) |
| Syncthing | Ordinary folder. [Asked for package support in 2017, declined](https://github.com/syncthing/syncthing/issues/4608) | No |
| Unison | [`atomic` makes a folder one conflict](https://github.com/bcpierce00/unison/blob/db03512085ca3b36b744fea741be80988631e402/src/recon.ml#L676-L688), but [does nothing if only one side changed](https://github.com/bcpierce00/unison/issues/1047) | Only for a new or wholly replaced folder, [with a repair log](https://github.com/bcpierce00/unison/blob/db03512085ca3b36b744fea741be80988631e402/src/files.ml#L336-L367) |
| Mutagen | [Collects everything first](https://mutagen.io/documentation/synchronization/staging/), then [applies change by change](https://github.com/mutagen-io/mutagen/blob/6ccfeaaf4dfd261e59ef9aac56e3c157b62e605b/pkg/synchronization/core/transition.go#L938-L1017) | No |
| rsync | [`--delay-updates` renames everything at the end](https://github.com/RsyncProject/rsync/blob/aeec62c85e8246abf515db3af94ffa91237b245b/rsync.1.md?plain=1#L4084-L4114); the [`atomic-rsync` script](https://github.com/RsyncProject/rsync/blob/aeec62c85e8246abf515db3af94ffa91237b245b/support/atomic-rsync) swaps a whole tree | Only the script, and only through a symbolic link |
| git | [A commit points to one tree](https://github.com/git/git/blob/dec13ab65fd1479d0d70a320aeac692fd289dcf2/Documentation/gitdatamodel.adoc) | In the repository. [Checkout isn't](https://github.com/git/git/blob/dec13ab65fd1479d0d70a320aeac692fd289dcf2/unpack-trees.c#L473-L560) |
| Perforce | [A submit is all or nothing](https://help.perforce.com/helix-core/server-apps/cmdref/current/Content/CmdRef/p4_submit.html) | On the server |

**The lesson:** switching a group at once on the server is a solved problem: send the contents first, then publish one small record. None of the open-source tools studied switches a changed folder at once on the receiving disk. Those that manage it on a Mac make the package a single item.

### Everything else

| Area | What others do | Filgruvan | |
|---|---|---|---|
| Executable bit | Kept by [Seafile](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/common/index/index.h#L345-L353), [git](https://github.com/git/git/blob/dec13ab65fd1479d0d70a320aeac692fd289dcf2/Documentation/gitdatamodel.adoc), [Mutagen](https://mutagen.io/documentation/synchronization/permissions/) | Kept, but lost in conflict copies; a restored version keeps the current bit | Tested |
| Other permissions, ACLs, locked flag | Opt-in in [Unison](https://github.com/bcpierce00/unison/blob/db03512085ca3b36b744fea741be80988631e402/doc/unison-manual.tex#L2242-L2330) and [rsync](https://github.com/RsyncProject/rsync/blob/aeec62c85e8246abf515db3af94ffa91237b245b/rsync.1.md?plain=1#L1712-L1750). iCloud [strips "locked"](https://eclecticlight.co/2026/12/09/what-does-doesnt-get-synced-in-icloud-drive/) | Not kept. File Provider has [only the owner's read, write and execute bits](https://developer.apple.com/documentation/fileprovider/nsfileproviderfilesystemflags). "Read-only" is undone | Tested |
| Extended attributes, tags | Dropbox has a [fixed list](https://help.dropbox.com/sync/extended-attributes). OneDrive [doesn't sync them](https://techcommunity.microsoft.com/blog/onedriveblog/inside-the-new-files-on-demand-experience-on-macos/3058922). Syncthing: [opt-in](https://docs.syncthing.net/advanced/folder-sync-xattrs.html) | Keeps all that macOS offers. macOS allows [about 32 KiB per item](https://developer.apple.com/documentation/fileprovider/nsfileprovideritemprotocol/extendedattributes) | Tested |
| Resource fork | Kept by [Unison](https://github.com/bcpierce00/unison/blob/db03512085ca3b36b744fea741be80988631e402/src/osx.ml#L33-L60) and [Dropbox](https://help.dropbox.com/sync/extended-attributes) | **Lost silently** | Tested |
| Dates | Often [whole seconds](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/vc-utils.c#L110-L123) | Good: milliseconds, any year | Tested |
| Symbolic links | Kept as links by [Dropbox](https://help.dropbox.com/sync/symlinks), [Syncthing](https://docs.syncthing.net/users/faq.html#what-things-are-synced), [git](https://github.com/git/git/blob/dec13ab65fd1479d0d70a320aeac692fd289dcf2/Documentation/config/core.adoc#L244-L253). [Ignored by Nextcloud](https://github.com/nextcloud/desktop/blob/2ba34b1aa64cfb771bfe3479eb1a0ca53bef270e/src/libsync/discovery.cpp#L406-L417). OneDrive uploads them as [text files](https://techcommunity.microsoft.com/blog/onedriveblog/inside-the-new-files-on-demand-experience-on-macos/3058922) | Not synced; they stay on the Mac where they are. Loops can't occur | Tested |
| Aliases | [Damaged by Resilio](https://docs.resilio.com/content/reference-information/agent_and_symbolic_links_hard_links_directory_junctions/) | Contents kept, but it comes back typed as plain data, not as an alias | Tested |
| Hard links | Become separate files nearly everywhere; rsync needs [`-H`](https://github.com/RsyncProject/rsync/blob/aeec62c85e8246abf515db3af94ffa91237b245b/rsync.1.md?plain=1#L1623) | Separate files. macOS refuses "Remove Download" for them | Read |
| Upper and lower case, Unicode forms | [Syncthing](https://docs.syncthing.net/users/syncing.html#case-sensitivity-in-file-names) refuses clashes, [Dropbox](https://help.dropbox.com/organize/case-conflict) renames | Good for most. Differs from the Mac for `ß`/`SS`, Greek final `ς`, ligatures | Tested |
| Long names | [255 characters](https://proton.me/support/drive-filenames) at Proton Drive | 255 *bytes*: 86 Japanese characters are too many, though the Mac allows 255 | Tested |
| Names Windows refuses | Checked by [Syncthing](https://github.com/syncthing/syncthing/blob/3875bc41607eb4843d7d95deb607ac5fe5d6efde/lib/fs/util.go#L55-L81), [OneDrive](https://support.microsoft.com/en-us/onedrive/restrictions-and-limitations-in-onedrive-and-sharepoint) | Accepted. Right for Macs only | Tested |
| Edit against edit | A copy beside the original, in most | Good: a named copy, nothing lost except its metadata | Tested |
| Edit against delete | [The edit wins](https://mutagen.io/documentation/synchronization/) | Good if the delete comes second. If the edit comes second, it goes into the Trash unseen | Tested |
| Folder delete against new files | [Syncthing](https://github.com/syncthing/syncthing/blob/3875bc41607eb4843d7d95deb607ac5fe5d6efde/lib/model/folder_sendrecv.go#L2055-L2154) and [Seafile](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/repo-mgr.c#L6277-L6345) keep them | **Deletes them for good** when the Trash is bypassed | Tested |
| Moves that form a cycle | Dropbox: [the first move wins](https://dropbox.tech/infrastructure/rewriting-the-heart-of-our-sync-engine) | The second move is refused and stays stuck as an error | Tested |
| File changes while uploading | [Compared before and after](https://github.com/syncthing/syncthing/blob/3875bc41607eb4843d7d95deb607ac5fe5d6efde/lib/scanner/blockqueue.go#L18-L57) by Syncthing | Good for files: macOS [hands over a copy](https://developer.apple.com/videos/play/wwdc2021/10182/). Unknown for packages | Reported |
| Safe saves | [Temporary folders ignored](https://github.com/nextcloud/desktop/blob/2ba34b1aa64cfb771bfe3479eb1a0ca53bef270e/sync-exclude.lst#L1-L75) by Nextcloud | Left to macOS, which [reports them as an edit](https://developer.apple.com/videos/play/wwdc2021/10182/) | Reported |
| Lock and temporary files, ignore rules | Lists in [Dropbox](https://help.dropbox.com/sync/files-not-syncing), [Seafile](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/repo-mgr.c#L68-L82), Nextcloud | None. Whatever macOS offers is synced | Read |
| Live databases | [SQLite](https://www.sqlite.org/howtocorrupt.html#_mispairing_database_files_and_hot_journals_), [Apple](https://support.apple.com/en-us/108345) and [git](https://git-scm.com/docs/gitfaq#sync-working-tree) all advise against it. Dropbox [refuses Photos and Final Cut libraries](https://help.dropbox.com/installs/macos-support-for-expected-changes) | No protection, no warning | Read |
| Sparse files | [Kept](https://eclecticlight.co/2024/03/07/icloud-drive-in-sonoma-clones-sparse-files-versions-and-more/) by iCloud | Contents right; every zero is sent and stored | Tested |
| Interrupted transfers, crashes | [Contents reach the disk before the record](https://github.com/syncthing/syncthing/blob/3875bc41607eb4843d7d95deb607ac5fe5d6efde/lib/model/folder_sendrecv.go#L1825-L1912) in Syncthing | Good: same order, uploads resume. One gap when an answer is lost | Tested, read |
| Full disk, quota | Checked [before and after](https://github.com/haiwen/seafile-server/blob/61e09ed837695ec2047f14ae7db961113c166528/fileserver/sync_api.go#L1079-L1087) by Seafile | Good: checked before, 1 GB kept free, retried later | Read |
| Wrong clock | Resilio [refuses to work](https://docs.resilio.com/content/troubleshooting/error-messages/excessive_time_difference_error/) | Good: the clock decides nothing except matching after a re-import | Read |
| Server restored from backup | Nextcloud: [a fingerprint makes clients resend](https://github.com/nextcloud/documentation/blob/574563da89e531b3e91ecffbe37f220e224f8740/admin_manual/maintenance/restore.rst#L109-L131) | Similar: Macs compare everything again, but only by size and date | Read |
| Permission lost mid-edit | [Kept and flagged](https://github.com/nextcloud/desktop/blob/2ba34b1aa64cfb771bfe3479eb1a0ca53bef270e/src/libsync/discovery.cpp#L2193-L2282) by Nextcloud | If someone becomes a viewer, the file stays and shows an error. If they lose the space entirely: unclear | Read |
| Mass deletes | [Seafile](https://github.com/haiwen/seafile/blob/5826a1330038420204ddde57973f575cff9184ea/daemon/sync-mgr.c#L1318-L1362) and [OneDrive](https://learn.microsoft.com/en-us/sharepoint/deploy-and-configure-on-macos) ask | No question asked | Read |
| Very large folders | Dropbox and OneDrive advise [at most 300,000 items](https://help.dropbox.com/installs/macos-support-for-expected-changes) in all | 8,000 in one folder is fine. Comparing them again takes about 22 minutes | Tested |

---

## Filgruvan's gaps, worst first

### Data loss or corruption

#### 1. Packages are stored as empty folders
*Filgruvan's part tested; macOS's part reported.*

- **What happens:** [`create`](../mac/Sources/Files/FilesExtension.swift#L143) treats anything folder-like as a plain folder and never looks at the contents it was given. The server gets an empty folder and macOS is told that all is well.
- **Afterwards:** opening it on another Mac fails ("Only a file has contents"). Saving it fails too, without a useful message.
- **Why it's the worst:** the user sees a synced document. "Remove Download", or macOS making room, may then discard the only copy. Signing out keeps only [what macOS thinks is unsent](../mac/Sources/App/Sync.swift#L102), which this isn't. These last steps are inferred, not tested.
- **The reverse:** a package dropped into the web interface arrives with its files, but the Mac is [told it is a package](../mac/Sources/Files/FileItem.swift#L23) and then can't fetch it.
- **Fix now (small):** refuse a package with "can't be synced", which leaves it on the Mac and says so in Finder. Don't use "excluded from sync": for something already on the server, macOS then [downloads it all and deletes it there](https://github.com/nextcloud/desktop/issues/9827).
- **Find the victims:** folders on the server with a package's ending and nothing inside.

#### 2. A package synced as a folder can be half old, half new
*Tested.*

- This happens to packages macOS doesn't recognise, [such as `.framework`](https://github.com/nextcloud/desktop/issues/9827). Which ones depends on the apps installed. The test Mac also had no declared type for `.logicx`, `.fcpbundle` and `.scriv`, though macOS may know some of them by other means.
- After the first of two files was saved, others already had the new first file with the old second one.
- When two people edited it, the package ended up with one person's `index.xml`, the other's `page2.xml` and a conflict copy *inside* the package.
- The [recommended design](#packages-recommended-design) fixes it for recognised packages. For the rest it can only be narrowed.

#### 3. Deleting a folder for good takes others' new work with it
*Tested.*

- With "Delete Immediately" or `rm -r`, [`deleteItem`](../mac/Sources/Files/FilesExtension.swift#L280) checks for newer changes only for single files, not for folders.
- A file changed and a file added on another Mac were both gone from the server and not in the Trash. Their history goes with them (*read*).
- Moving a folder to the Trash is safe: everything can be restored for 30 days (*read*).
- **Fix:** let the server put such folders into the Trash, or refuse if anything inside is newer than this Mac has seen. The first is simpler and safer.

#### 4. Saving a file that someone else trashed hides the work
*Tested.*

- The save is accepted and goes into the Trash, where it is deleted after 30 days. Nobody is told. A file inside a trashed folder even reports that it isn't in the Trash.
- **Fix:** a save to a trashed file brings it back, or makes a copy in the nearest folder that still exists.

#### 5. Different files of the same size and date count as the same
*Tested.*

- When macOS builds its records again (after a server restore, for example), a file [with matching size and date is taken as identical](../mac/Sources/Files/FilesExtension.swift#L181). In the test the server had `AAAA` and the Mac `BBBB`, and macOS was told they were the same, so nothing would ever correct it.
- Rare, but silent and permanent.
- After a restore, revision numbers can also be [used a second time](../server/src/main.rs#L186) for different contents. *Read.*
- **Fix:** store a SHA-256 of each file's contents and compare that. The package design needs it anyway.

#### 6. A lost answer after a conflict confuses the two files
*Server's part tested; consequence read.*

- If the connection drops just after a conflicting save, the Mac asks again. The server then answers with the *conflict copy*, [without saying it is one](../server/src/model.rs#L678). The Mac would take it for the original, whose newer contents may then be shown under the wrong file.
- **Fix:** remember the full answer for each upload and repeat it.

#### 7. Resource forks disappear
*Tested.*

- 5,000 bytes were sent, none came back, and no error appeared. Mostly old fonts, old documents and custom icons are affected; an old font can be empty without it.
- **Fix:** upload it as a second part of the contents. Until then, refuse files that have one.

### Metadata lost or wrong

#### 8. Conflict copies and restored versions lose their details
*Tested.*

- A conflict copy loses the executable bit, tags, attributes and creation date.
- Restoring an old version brings back the contents but not the executable bit and tags of that time.
- Restoring a folder leaves files that were added later. For a package, that makes a mixture.
- **Fix:** send all details with each save, and store them with the version.

#### 9. Saving and renaming at once can rename someone else's file
*Tested.*

- If Ann saves and renames a file that Bob has changed, Bob's version gets Ann's new name, and Ann's work becomes the copy. The rename [goes first, on its own](../mac/Sources/Files/FilesExtension.swift#L236). Apple says [name and contents belong together](https://developer.apple.com/documentation/fileprovider/nsfileproviderreplicatedextension).
- **Fix:** one request for both, decided together.

#### 10. Symbolic links don't sync
*Tested.*

- This breaks code projects, frameworks and most apps for everyone else.
- **Fix:** keep a link as its target text, and never follow it on the server.

### Confusing, or limited

| # | Gap | Fix | |
|---|---|---|---|
| 11 | Live databases, Photos libraries and git repositories are synced file by file and can be damaged | Refuse known libraries visibly; warn about the rest | Read |
| 12 | If Ann trashes a shared folder, Bob's files in it vanish for him and aren't in his Trash. He can find them in history | Show everyone in the space what was trashed | Tested |
| 13 | Two folders moved into each other on two Macs: the second move stays an error | Answer with where the folder really is | Tested |
| 14 | Names of more than 255 bytes are refused | Allow 255 UTF-16 units, as the Mac does | Tested |
| 15 | `straße` and `STRASSE` are two files on the server but one name on the Mac, so macOS renames one | Use full Unicode case folding | Tested |
| 16 | "Read-only" and "locked" aren't kept | Keep read-only. "Locked" isn't possible | Tested |
| 17 | Comparing a folder again looks up each name separately: 0.17 s each with 8,000 items | Look names up directly | Tested |
| 18 | A mass delete goes through without a question | Ask above a limit, say 500 files | Read |
| 19 | No ignore list | Start with Office lock files (`~$…`) and `.nosync` | Read |
| 20 | Aliases come back as plain data | Remember the type | Tested |

---

## Packages: recommended design

### Three designs compared

| | A. Grouped commit | **B. Manifest** | C. One file |
|---|---|---|---|
| Idea | Files stay separate items; a group of changes is committed together | One item; a list of files that switches at once | One item; packed into one archive |
| Server switches at once | Yes | **Yes** | Yes |
| Receiving Mac switches at once | **No.** File Provider delivers items one by one | Yes, as far as macOS replaces one item at once | Same as B |
| When a save is finished | Unknown: macOS sends each file separately | macOS reports the package once | Same as B |
| Small edit to a big package | Sends the changed file | **Sends the changed files** | Sends everything. [A user of Mountain Duck](https://github.com/iterate-ch/cyberduck/discussions/17521) saw 3 GB sent again for a small change |
| Links inside | Needs links as items | In the manifest | In the archive, if macOS packs them (unknown) |
| Conflict | Hard: whole set of items | Whole package becomes a copy | Same as B |
| History and restore | Must be grouped | One version of one item | Same as B |
| Web interface | A folder, as today | One item, downloads as `.zip`; its contents could be listed | One closed file |
| Apple's rules | Fine | **Outside the text:** a download "must be a regular file" | Within the text, but uses an [undocumented setting](https://github.com/ProtonDriveApps/mac-drive) and format |

**B is the best fit.** A can't work on the receiving side. C works, and is what Dropbox and OneDrive chose, but it sends everything each time, and what is inside stays a closed box. If the live test shows that macOS doesn't take a folder as a download reliably, C is the way back, and the server part of B still serves it.

### How it works

**On the server**

- A new kind of item, `package`. It behaves like a file: one revision, versions, Trash, conflicts and quota all work as they do now.
- Its version is a manifest: for each entry the path, kind (file, folder, link), contents, SHA-256, size, date, executable bit, attributes and link target.
- Contents are the encrypted objects that exist today. They never change, so versions can share them.
- Being a package is recorded once and never guessed again, because [Macs disagree](https://github.com/nextcloud/desktop/issues/9827) depending on their apps.

**Saving**

1. macOS hands over the package. The extension lists every entry, reads the files and calculates their hashes.
2. It lists them again. If anything changed meanwhile, it stops with a passing error, and macOS tries again.
3. It asks for the manifest it started from, and uploads only files whose hash isn't in there.
4. It sends the new manifest with the revision it is based on, plus any new name.
5. In one transaction the server checks the revision, checks that every object is either new from this person or part of this package's versions, and switches. A failure before this point changes nothing.

**Opening**

1. The extension gets one manifest and all its files into a private folder, and checks every hash.
2. It creates links last and never writes through one. It refuses paths that lead outside, and names that clash on a Mac.
3. Only the finished folder goes to macOS. Apple has [a call that offers the existing version](https://developer.apple.com/documentation/fileprovider/nsfileproviderincrementalcontentfetching), which could save downloading unchanged files. Whether it is used for packages is unknown.

**The other questions**

| Question | Answer |
|---|---|
| When is a save finished? | Nobody can know for certain. Apps that write a new package and swap it in are safe. Apps that write inside the package may be caught halfway; the double check narrows that, the next save corrects it, and older versions remain |
| Two people edit | The later save becomes a whole package beside the first: `Plan (Ann Berg’s conflicted copy 2026-12-22).rtfd`. Never mixed. Same contents: no conflict |
| History and restore | Restoring points to an old manifest, so it is all or nothing, with its executable bits and tags |
| Web interface | One item. Downloads as `.zip` with links and executable bits. Dropping a package in should be refused at first, asking for a Mac: a browser doesn't pass on executable bits |
| Apps inside | Signed apps need links, executable bits and exact contents. All are in the manifest |
| Live databases in a package | They arrive together, which is better than today. But [replacing an open database is unsafe](https://www.sqlite.org/howtocorrupt.html#_unlinking_or_renaming_a_database_file_while_in_use), so Photos and similar libraries stay refused |
| Existing empty folders | The contents are only on the Mac they came from. That Mac must send them again. An empty folder must never replace a full one |
| Existing packages with files | Turn each into a package under a new identity, in one transaction. macOS doesn't allow an item to change from folder to package |
| Older apps | They don't know the new kind, and one such item would make a whole listing unreadable. The server should ask them to update before the first package is stored |

### What File Provider makes impossible

- **Switching several items at once.** Nothing in the interface promises that, not even for changes reported together. So a package must be one item.
- **Grouping packages macOS doesn't recognise.** `.framework` and unknown endings come file by file. Filgruvan could wait for the parts with [`waitForChanges(below:)`](https://developer.apple.com/documentation/fileprovider/nsfileprovidermanager) and commit them together. The receiving side would still show them one by one.
- **Knowing that an app has finished saving.** Only apps that use Apple's new pause and upload calls (macOS 26) say so.
- **Keeping ACLs, "locked" or group permissions** of ordinary items.
- **Changing a folder into a package** without a new identity.

### Rough size

Lines are estimates, tests included. Filgruvan has about 9,000 now.

| Step | Contents | Lines |
|---|---|---|
| **0. Stop the loss** | Refuse whole packages visibly, list the empty folders | 100 |
| **1. Live test** | Turn on the test app, answer the questions below | none in Filgruvan |
| **2. Server** | Manifests, commit, checks, clean-up of unused objects, quota, history | 1,000–1,400 |
| **3. Mac** | List, hash, send, build, conflicts, links | 800–1,100 |
| **4. Web** | One item, `.zip` download, history | 300–400 |
| **5. Moving over** | Existing folders, older apps | 250–400 |
| Later | Unrecognised packages; sending only parts of large files | 500 or more |

The most delicate part is the clean-up of unused objects in step 2. It must know about manifests, or it deletes contents still in use.

### Open questions

**For the live test.** These were to decide between B and C, and are [answered](#the-live-test):

1. Does macOS hand over each kind of package whole on this version, and does it accept a folder as a download?
2. Does a new version replace the old one at once, also while an app has it open?
3. Is what the extension gets a fixed copy, or can it change while being read?
4. Do real saves from TextEdit, Pages and Keynote arrive as one change of the same item?
5. Do links, executable bits and attributes inside survive?
6. What does a Mac do with a package whose ending it doesn't know?

**To decide:**

1. Should Photos, Final Cut and similar libraries be refused? *Recommended: yes.*
2. May the server require the newest app? *Recommended: yes. The alternative is hiding packages from older ones.*
3. How large may a package be? A limit on the number of files, say 100,000, keeps saves and history quick.

---

## Smaller fixes

Independent of packages, each small, in the suggested order:

1. Put folders deleted for good into the Trash instead (3).
2. Bring a trashed file back when it is saved (4).
3. Repeat the full answer after a lost connection (6).
4. Send name, contents and details in one request, and keep them in conflict copies (8, 9).
5. Store the details with each version, and restore them (8).
6. Refuse files with a resource fork until they are supported (7).
7. Answer a cyclic move with the folder's real place (13).
8. Allow longer names, and compare them as the Mac does (14, 15). Existing names may clash and need a check first.
9. Look names up directly when comparing again (17).
10. Show trashed items to everyone in a shared space (12).

Links (10) and hashes (5) belong with the package work.

## What already works well

- A save based on an old version never overwrites a newer one (*tested*).
- Deleting a single file that someone else has changed is refused (*tested*).
- Contents are on disk before the database mentions them, and interrupted uploads resume (*read*).
- Names in different Unicode forms match, and renaming only the case works (*tested*).
- Dates survive to the millisecond (*tested*).
- After a server restore, Macs notice and compare everything again (*read*).

## Limits of this study

- No other product was run.
- Apple's developer forums weren't readable for an automated client, so Apple's answers there are missing.
- OneDrive's blog was read through a tool that returns extracts.
- Nextcloud's package support is an unmerged draft, described by its author.
- Nothing usable was found on Google Drive's packages, or on what is inside a `.pkgf` file.
- Not looked into: ownCloud, Time Machine, Synology, Egnyte. Resilio only through its business documentation.
