# Keeping folders downloaded

A study from 22 December 2026, at commit `d34f1ab`, and what was built since.

| Part | Now |
|---|---|
| Server | Built: [choices](../server/src/model/keeping.rs), change feed, the two calls |
| Web | Built: menu, marks, and a list under *Your devices* |
| Finder | Built: [the two commands](../mac/Sources/Files/Keeping.swift), the policy and a pin beside the name |
| Mac app | Built: [size check](../mac/Sources/App/KeptFolders.swift) and [list](../mac/Sources/App/KeptSection.swift) in the account window, shown while there is something to choose |
| Sync or not | Built since: [a switch on each Mac, and one on the server](#a-choice-for-one-mac), both on at first |
| iPhone and iPad | Left out: the choice is for Macs, and iOS has no such policy |

Links to code in the study point at lines that have moved since. [What is different from the plan](#built-differently) and [what was tried in Finder](#tried-in-finder) come first.

### After the correctness review

- A pin on a folder survives moving it inside another independently pinned folder, combining the lists and moving it back out. Explicitly choosing for the parent still resets child choices.
- The change feed counts filtered records toward page progress. An empty page with more results is valid.
- Each account location keeps its own decisions. An involuntary logout preserves declined downloads. The app budgets what is still to be downloaded, by the sizes of the files that are here and not by their number.
- The extension keeps local changes pending until File Provider returns a matching receipt. An interrupted notification can be delivered again.

### Built differently

| Planned | Built | Why |
|---|---|---|
| This Mac stores what it *leaves out* | It stores what it *takes on*, too. A folder counts here only after that | Otherwise macOS could start before the app had looked at the size |
| *Remove Download* ends the keeping when macOS refuses to remove | It looks up what is kept first | For a kept folder that hasn't arrived yet, macOS says "removed" and keeps it anyway. If something inside is kept, its error doesn't say so (*tested*) |
| Up to 30 seconds of trying | That long only while macOS says "kept", else 10. Then the rest goes, and what stays is named | One open file held up everything for 30 seconds (*tested*) |
| *Remove Download* always offered | Only where something is here, or is kept | The rule can use `isDownloaded` (*tested*) |

*Remove Download* on a Mac that leaves a folder out only removes the files there. The keeping goes on elsewhere.

### A choice for one Mac

Syncing takes both: the server (`sync_kept_folders`, on by default) and the Mac (*Sync kept folders with my other Macs*, on by default). If either is off, a Mac is *apart* and has its own choice.

| | How |
|---|---|
| Where the choice is | On the Mac, in [the same lists](../mac/Sources/Shared/KeptHere.swift) that say what it goes along with, plus what it leaves out inside a kept folder |
| Sizes | The server still counts. The Mac sends its choices with `POST /api/keeps`, and they aren't stored |
| The others' choice | The Mac sends a header (`x-filgruvan-keeps-apart`), and the server says nothing of it |
| Going apart | It goes on with what it keeps at that moment, exceptions included. Nothing is removed, and the other Macs notice nothing |
| Coming back | `PUT /api/keeps` adds its choices to the others'. If they disagree about a folder, it is kept. What this Mac left out before, it still leaves out |
| Turned off on the server | What was synced stays stored and can be read, but not changed. Each Mac starts from it, also one that was away that day. A new Mac starts with nothing |
| The session ends without the user's doing | The choice stays on the Mac for when they sign in again. *Sign Out* forgets it, and the switch with it |
| No connection | The switch is remembered and takes effect with the next one |

An app from before this goes on as it was on a server that is off, but its two commands fail there.

### Tried in Finder

With a copy of the app that has its own identifiers, on a local server, macOS 27.2.1:

- **A new Mac:** two folders were kept before it signed in, one of them three levels down. Both were found within 40 seconds without anyone opening them. 12 of 15 files were there after 80 seconds, the last three within 3 minutes. A folder that wasn't kept stayed away.
- **Chosen on the web:** the folder began to arrive after 30 seconds. The app asks at most that often, as the server adds up sizes to answer.
- **It can take longer to start.** In another test on a busy Mac, macOS waited more than 6 minutes before the first download, and then went on by the minute. It decides that by itself; asking again, from the app or the extension, changes nothing. Opening the folder brings the files at once.
- **Finder's menu:** its own *Remove Download* is gone, *Download Now* and the cloud stay. The two commands show on the right items, do what they say, and the pin comes and goes with them.
- **Removing** took 1 to 6 seconds for a kept folder.

**Not tried:** how Finder shows the message when something couldn't be removed.

The wish: mark some folders as downloaded to disk. On a new computer they should come down by themselves. A change made in Finder should reach the server and the other computers.

"A new server" is read here as setting up Filgruvan on **a new Mac**, because folders are downloaded to Macs, not to servers. That includes a Mac that signs in again after its files were removed. A new *server* only knows the choices if it was restored from a backup of the old one.

## Short answer

| Question | Answer |
|---|---|
| **Can folders be kept downloaded?** | **Yes.** macOS has a policy for it, on every version Filgruvan supports. It covers everything inside, files that others add later, and packages. macOS then refuses to remove them |
| **Can a new Mac get them by itself?** | **Yes**, without anyone opening the folder. For a folder that isn't at the top level, the app must ask macOS for it once. Many files take time: about 190 small ones a minute, and one level of folders a minute |
| **Can changes made in Finder be noticed and synced?** | **Only if they are made with Filgruvan's own commands.** macOS says *that* something was downloaded or removed, never *who* wanted it. A click on Finder's cloud looks the same as macOS downloading by itself |

**Recommendation: build it**, on the [terms decided since](#decided), with two commands of Filgruvan's own in Finder's right-click menu:

- **Keep Downloaded** marks the folder for this person, on all their Macs.
- **Remove Download** takes the place of Finder's own. On a kept folder it also ends the keeping, on all their Macs.

Opening a file, Finder's *Download Now*, and macOS making room change nothing on the server. The choice belongs to a person. Each Mac can leave folders out, and asks first if they wouldn't fit.

No other product was found that carries a person's own choice to their other computers.

Rough size: 850 to 1,200 lines, tests included.

### How sure this is

| Label | Meaning |
|---|---|
| **Tested** | Done on macOS 27.2.1, with a small separate app that has its own Finder location and made-up files. On battery (64 to 57%), with Low Power Mode off. Another test ran on the same Mac, so times are rough |
| **Read** | Found in Apple's documentation, the SDK's header files or Filgruvan's code |
| **Reported** | Someone else says so. Not checked here |

**Not tested:** macOS 15 and 26, a full disk, Low Power Mode, metered networks. See [what is still open](#what-is-still-open).

---

## Keeping a folder downloaded

Each item can tell macOS its [content policy](https://developer.apple.com/documentation/fileprovider/nsfileprovidercontentpolicy), from macOS 13 on. Filgruvan supports 15 and later, so nothing older needs a substitute. Today [every item says "as its folder"](../mac/Sources/Files/FileItem.swift#L80), and the top says "when opened". The policy needed here is *download eagerly and keep downloaded*.

| Question | Answer | |
|---|---|---|
| Does it cover what is inside? | Yes. A tree of 6 levels and a folder of 1,500 files came down whole, though never opened | Tested |
| Files that others add later? | They come by themselves, within 4 seconds. A file in a *new* folder took about a minute | Tested |
| New contents of a kept file? | Come at once | Tested |
| Packages? | Yes, like files | Tested |
| Can something inside be left out? | Yes. An item with its own "when opened" can be removed, while the files beside it can't. The nearest choice wins | Tested |
| Moving a kept folder? | It stays kept, also in another folder | Tested |
| Moving a file out of a kept folder? | It stays on the Mac, but can now be removed | Tested |
| Moving something in? | It is downloaded | Tested |
| Can a kept file be removed? | No. macOS answers "cannot be evicted" (error -2008), also to the app itself | Tested |
| How soon after the keeping ends? | After 2 seconds. Others saw [5 to 10](https://github.com/alecdwm/sshdrive/blob/972ad1c273c3bb3fb3f50de4a03b87890156bf70/docs/quirks/macos.md) | Tested, reported |
| If a download fails? | macOS tries again after about 5, 10, 20 and 40 seconds, and gets there once the server answers | Tested |

### What Finder shows

- **Nothing marks a kept folder.** It only loses its cloud once everything in it is there. A kept folder with an exception inside keeps the cloud (*tested*). Filgruvan needs a badge of its own, which [File Provider allows](https://developer.apple.com/documentation/fileprovider/nsfileprovideritemdecorating) (*read*).
- **Finder's own "Keep Downloaded" is only for iCloud Drive.** Others didn't get it on [macOS 26.4](https://github.com/alecdwm/sshdrive/blob/972ad1c273c3bb3fb3f50de4a03b87890156bf70/docs/quirks/macos.md#L114) or [27](https://github.com/allpan3/tinymounter/blob/caa67e0eda623dbdaf2bbb738bd5a65d9d987b79/docs/prototype.md) (*reported*).
- **iCloud's mark can't be borrowed.** It is an extended attribute, `com.apple.fileprovider.pinned`. Set by hand in the test location it reached the extension, but macOS ignored it (*tested*).
- **"Remove Download" is still offered on kept items, and fails** ([Nextcloud](https://github.com/nextcloud/desktop/issues/9891), *reported*). A setting in the extension hides it (*read*).

---

## A new Mac

| Situation | What happened | |
|---|---|---|
| A kept folder at the top level | Listed within 0.3 to 60 seconds of adding the location. Its files followed one to two minutes after adding it | Tested, 7 times |
| **A kept folder further down, whose parents nobody opened** | **Never noticed**, also when the server reported it as changed | Tested |
| The same, after the app asked macOS for it by ID ([`requestDownloadForItem`](https://developer.apple.com/documentation/fileprovider/nsfileprovidermanager/requestdownloadforitem(withidentifier:requestedrange:completionhandler:))) | Found within 1 second, parents included. Its files were fetched 8 seconds later | Tested |
| Signing in again after everything was removed | The same as a new Mac. No second *Enable* click | Tested |

The second row is the normal case for Filgruvan: the top level holds the spaces, and people will mark folders inside them. So **the app must ask for each kept folder**, after sign-in and whenever one is marked elsewhere.

### In what order, and how fast

macOS works in rounds of one minute (*tested*). In each round it goes one level deeper and fetches about 190 files:

| | Rate | 10,000 small files |
|---|---|---|
| macOS alone | About 190 files a minute | Nearly an hour |
| The app asks for each file | About 20 a second, starting at once | Under 10 minutes |

The files were 20 to 300 KB. For large ones the network decides. macOS 27 has a new policy that [keeps folders listed](https://developer.apple.com/documentation/fileprovider/nsfileprovidernamespacepolicy); it was no faster (*tested*).

This may explain an [open Nextcloud report](https://github.com/nextcloud/desktop/issues/11011) of 7,700 files in 2,200 folders that hadn't come after 30 minutes. People will need to see that something is happening.

### Disk, battery, network

- **Low disk:** macOS removes files that weren't used for long, and [doesn't involve the extension](https://developer.apple.com/videos/play/wwdc2021/10182/). Kept ones are spared, by the SDK's header (*read*) and in [someone's test on macOS 27](https://github.com/allpan3/tinymounter/blob/caa67e0eda623dbdaf2bbb738bd5a65d9d987b79/docs/prototype.md) (*reported*).
- **The other side of that:** a kept folder can fill the disk, and macOS won't help. Filgruvan has to compare sizes *before* it starts.
- **Battery:** downloads ran on battery (*tested*).
- **Low Power Mode, Low Data Mode, metered networks:** Apple's staff only say that downloads [wait depending on the Mac's condition](https://developer.apple.com/forums/thread/762894) (*reported*). Nothing was tested.

---

## Noticing changes made in Finder

This decides the design. macOS tells the app and the extension that "the set of downloaded items changed", within about 0.25 seconds. Both must then read the whole set and compare it with the last one.

| What happened | Is Filgruvan told? | What the request says | Certainly the user's wish? |
|---|---|---|---|
| A program reads a file | Yes | Not from the system, not from Finder | No, only that something read it. Backup or search tools do too |
| A click on Finder's cloud (*Download Now*) on a folder | Yes. All of it was there within a second | Folders: from Finder. **Files: from the system** | **No** |
| macOS downloads a kept file | Yes | From the system | No |
| The app asks for a download | Yes | From the system | Filgruvan knows, as it asked |
| A download is removed | Yes | Nothing. There is no request and no reason | **No** |
| macOS makes room | The same notice, by Apple's description | Nothing | No |
| *Keep Downloaded* of iCloud's kind | Not offered | | |
| **A command of Filgruvan's own** | Yes, and by name | Which command, on which items | **Yes** |

All but the last three rows are *tested*. The removals were done by another program through the public call for it, not from Finder's menu. The last row is *read*: Filgruvan already has [three such commands](../mac/Sources/Files/FilesExtension.swift#L541).

macOS itself seems to record why it removed something: its system files name an "eviction reason". Nothing public passes it on (*read*).

### Why not guess?

One could take "a whole folder arrived at once" as *Download Now*, and "a whole folder went" as *Remove Download*. The mistakes would be costly:

- A backup tool reads a folder, and every Mac downloads it.
- The laptop runs low on space, macOS clears a folder, and the desktop stops keeping it.

Each happens without anyone doing anything, and nobody would find the cause. So **only Filgruvan's own commands should change what is synced.**

### How to get most of the wish anyway

The user named *Remove Download* and *downloading a cloud file*. With Finder's own *Remove Download* hidden, [as Nextcloud and Proton Drive do](https://github.com/ProtonDriveApps/mac-drive/blob/cb70eced1a00d9c7519ba91a9cd004b03a8a81a2/ProtonDrive-macOS/ProtonDriveFileProviderMac/Info.plist#L35-L73), Filgruvan's command of that name is the only one, and it is a certain signal. It also ends the error on kept items.

Downloading is different. *Download Now* means "I need this now", and mostly isn't meant for every Mac. *Keep Downloaded* sits beside it for that.

---

## Whose setting is it?

| | A new Mac | A small laptop beside a large desktop | Verdict |
|---|---|---|---|
| One for each Mac | Starts empty | Works | Doesn't meet the wish |
| One per person, on all Macs | Gets everything | **Fills up the laptop** | Too strict |
| **One per person, and a Mac can leave folders out** | Gets everything that fits | Works | **Recommended** |

| Case | What should happen |
|---|---|
| Shared spaces | Each person's choice is their own. Nobody else sees it or is affected by it, viewers can choose too |
| A folder that isn't kept, inside a kept one | Possible: *Remove Download* on it makes an exception. The nearest choice wins |
| A kept folder inside one that isn't | Possible |
| Choosing for a folder that has other choices inside | They are cleared. "Keep this" means all of it |
| Moving or renaming, also by someone else | A folder with a choice of its own keeps it, as it goes by ID. Everything else follows the folder it is in |
| In the Trash | Not kept. If it is put back, it is kept again |
| Losing access to a space | The files go, as now. The choice stays, in case access returns |
| Two Macs at once | The later one counts, folder by folder. Nothing can be lost by it |
| No connection | The command says so and changes nothing |
| Ending it on one Mac | All Macs stop keeping it. Only this one removes the files. The others let macOS decide |

---

## How others do it

*Reported*, except where the link leads to source code, which was *read*.

| Product | Covers later files | Follows to other computers | Opening a file | Kept when the disk is full | An exception inside |
|---|---|---|---|---|---|
| **Filgruvan, as recommended** | Yes | **Yes, per person** | Doesn't keep it | Yes | Yes |
| [iCloud Drive](https://eclecticlight.co/2024/09/16/sequoia-introduces-pinning-to-icloud-drive/) | [Yes](https://eclecticlight.co/2024/10/02/pinning-icloud-drive-in-sequoia-is-bizarre-and-an-update-to-cirrus/) | No | Not found | Yes | [No](https://eclecticlight.co/2026/10/13/pin-files-in-icloud-drive/) |
| [OneDrive](https://support.microsoft.com/en-us/onedrive/save-disk-space-with-onedrive-files-on-demand-for-mac) | Yes | No, says so | Doesn't keep it | Yes | Not found |
| [Dropbox](https://help.dropbox.com/installs/macos-support-for-expected-changes) | Not found | Folder selection: [no](https://help.dropbox.com/sync/selective-sync-overview). Offline files: unclear | Doesn't keep it | Yes | Not found |
| [Google Drive](https://support.google.com/drive/answer/2375012?hl=en&co=GENIE.Platform%3DDesktop) | Yes | Not stated | Not found | Unclear | Not found |
| [Box Drive](https://support.box.com/hc/en-us/articles/360043697574-Making-Content-Available-Offline) | Yes | No | Not found | Not found | No |
| [Nextcloud, Mac](https://github.com/nextcloud/desktop/blob/d7c9d7e9b488818608080b5fb00aea0511ad8867/shell_integration/MacOSX/NextcloudFileProviderKit/Sources/NextcloudFileProviderKit/Item/Item%2BKeepDownloaded.swift#L27-L102) | Yes | No, only in a local database | Doesn't keep it | Yes, by policy | Yes |
| [Proton Drive, Mac](https://proton.me/support/proton-drive-macos-on-demand-sync) | Yes | No, only in a local database | Doesn't keep it | Yes | [Yes](https://github.com/ProtonDriveApps/mac-drive/blob/cb70eced1a00d9c7519ba91a9cd004b03a8a81a2/PDFileProvider/PDFileProvider/Items/NodeItem.swift#L206-L218) |
| [Mountain Duck](https://docs.cyberduck.io/mountainduck/connect/sync/) | Yes | Not found | Doesn't keep it | Yes | Not found |
| [Seafile SeaDrive](https://forum.seafile.com/t/seadrive-macos-has-no-way-to-keep-files-reliably-offline/25098) | Unclear | No | Not found | Unclear | Not found |
| [Syncthing](https://docs.syncthing.net/users/ignoring.html) | Downloads everything | Its ignore list isn't synced, but can include a file that is | | | |

**Does anyone sync the choice?** Not a person's own. The nearest are set by administrators: [Windows Offline Files](https://learn.microsoft.com/en-gb/windows/client-management/mdm/policy-csp-admx-offlinefiles), [Egnyte](https://www.egnyte.com/blog/post/configure-the-egnyte-desktop-experience-at-scale) and [Dropbox for teams](https://help.dropbox.com/sync/team-selective-sync). People do ask for it when they [change computers](https://techcommunity.microsoft.com/discussions/onedriveforbusiness/onedrive-folders-when-switching-to-a-new-computer/4445777). None of the makers explains why it is missing. Disk size is the likely reason.

**The lesson from Nextcloud:** it marks every single item in a kept folder, and had a run of bugs where [new](https://github.com/nextcloud/desktop/issues/10054) or [moved](https://github.com/nextcloud/desktop/issues/11764) items missed the mark. Store only the folders where someone chose, and let macOS pass it down.

---

## Recommended design

### On the server

A new table:

```sql
CREATE TABLE keeps (
    user TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    node TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    keep INTEGER,          -- 1 keep, 0 don't, null: as its folder again
    seq INTEGER NOT NULL,  -- when it last changed
    PRIMARY KEY (user, node)
) WITHOUT ROWID;
CREATE INDEX keeps_by_node ON keeps(node);
```

A choice that was taken back stays as null, so that other Macs hear of it. It goes when the old tombstones go.

**The change feed needs the most care.** [`changes`](../server/src/model.rs#L429) reads one sequence of changes that is the same for everyone in a space. A personal choice must not go in there: every colleague's Mac would be told that the folder changed. So `changes` also reads this person's rows in `keeps` and reports those items. The number comes from the same counter, so cursors stay as they are. The [live events](../server/src/api/mod.rs#L107) use the same function and then work too.

| Call | Does |
|---|---|
| `PUT /api/items/{id}/keep` with `true`, `false` or `null` | Sets this person's choice, and clears their others inside. A choice that only repeats the folder's isn't stored |
| `GET /api/keeps` | This person's kept folders, each with path, number of files and size. Leaves out what they can't see |
| `POST /api/keeps`, `PUT /api/keeps` | [Added since](#a-choice-for-one-mac): the same for a Mac's own choices, and adding those to the shared ones |
| `keep` on each item, only if set | This person's own choice for it |

Viewers may use it, as it changes nothing for others.

### On the Mac

**The extension:**

- Turns the choice into a policy: *keep* becomes eager, *don't keep* becomes "when opened", nothing becomes "as its folder". Trashed items get none.
- Adds the choice to the [version of the item's details](../mac/Sources/Files/FileItem.swift#L55), or macOS may not see that it changed. Only where one is set, so that nothing else looks changed after the update.
- Gets the two commands. Which one shows can depend on the choice of a folder above, which macOS passes down (*tested*).
- Hides Finder's *Remove Download* with [`NSExtensionFileProviderAllowsUserControlledEviction`](https://developer.apple.com/documentation/bundleresources/information-property-list/nsextension/nsextensionattributes). macOS can still make room.
- Its own *Remove Download*: end the keeping on the server if there is one, report the item, then remove it, trying again for a while. macOS stops at the first thing in a folder that it can't remove, so what is unsent or open has to be skipped and named.
- Shows a small badge on kept folders.

**The app:**

- After sign-in, at launch, and when the server reports a change, gets `/api/keeps` and asks macOS for each kept folder that isn't on this Mac yet.
- **Compares sizes first.** If less than 10% of the disk or 20 GB would stay free, it doesn't start, and asks which folders this Mac should have.
- Settings list the kept folders with their sizes, and a switch for each: *On this Mac*. What is switched off is stored on this Mac only, where the extension can read it, and gives the folder "when opened".
- Shows how much is still missing. It compares with what macOS says is on the Mac, and never says that all is there because it asked.

Not at first: having the app ask for each file. It is about six times as fast, but bypasses macOS's care for battery and network. A *Download now* button could do it when someone is waiting.

### On the web

- *Keep on my Macs* and *Stop keeping on my Macs* in a file's or folder's [menu](../server/web/files.js#L96), and a small mark beside its name.
- *Your devices* lists the kept folders with their sizes.

It says "my Macs", as the browser's own computer may not be one.

### Older versions

| | What happens |
|---|---|
| Older app, new server | It ignores the new field. Everything works as today, and nothing is kept |
| New app, older server | The server sends no choices, and the commands say that it needs an update. Finder's *Remove Download* is hidden all the same, so Filgruvan's own must work without the new call |
| Going back to an older server | Not possible without a backup: it can't open the newer database |

### Limits

- **Finder's *Download Now* and opening a file aren't synced.** That is on purpose.
- **Filgruvan's commands sit at the very bottom of the menu**, and not on a space's name in the sidebar (*reported*).
- **It isn't instant.** macOS decides when to download, in rounds of a minute.
- **The app must be running** for a folder marked elsewhere to arrive, unless its parent was opened on this Mac before.
- **Kept files never make room.** The size check happens before; a folder that grows later can still fill the disk. The app should warn, and never stop keeping by itself.
- **Administrators can see the choices** in the database, as they can file names.

### Rough size

Lines are estimates, tests included.

| Step | Contents | Lines |
|---|---|---|
| **1. Check first** | The [open points](#what-is-still-open) that could change the design, with the test app | none in Filgruvan |
| **2. Server** | Table, change feed, the two calls, tests | 250–350 |
| **3. Extension** | Policy, commands, *Remove Download*, badge, tests | 250–350 |
| **4. App** | Asking for folders, size check, settings, progress, tests | 250–350 |
| **5. Web** | Menu, mark, list | 100–150 |

Each step can go out alone, in this order. After step 3 folders are kept, but reach a new Mac only if they are at the top or their parents were opened. **Step 4 is what makes a new Mac work.** The riskiest part is the change feed in step 2: a mistake there shows one person's choices to another, or misses a change.

---

## What is still open

**Needs a test:**

1. **Finder's right-click menu.** *Tested since*, see [above](#tried-in-finder).
2. **Whether the extension itself can remove a download.** *Tested since: yes.* For a kept folder with files, it took 6 seconds and five tries after the keeping ended.
3. **macOS 15 and 26.** The policy exists there, but how deep and how fast it works was only tested on 27.2.1.
4. **A full disk.** The attempt with a small volume failed, as the test app couldn't make a location there.
5. **Low Power Mode and metered networks.**
6. **A folder that can't be listed.** Others saw macOS [hold it back until the app says the error is solved](https://github.com/alecdwm/sshdrive/blob/972ad1c273c3bb3fb3f50de4a03b87890156bf70/docs/quirks/macos.md).

## Decided

By the user on 22 December 2026, all as recommended:

1. The choice counts on all of a person's Macs, and each Mac can leave folders out.
2. A new Mac starts downloading without asking if the folders fit, and asks if they don't.
3. Filgruvan replaces Finder's *Remove Download* with its own.
4. *Remove Download* on a kept folder ends the keeping on all Macs. The others keep their files until they need the space.
5. Finder's *Download Now* only affects the Mac it is used on.

## Limits of this study

- One Mac, one version of macOS, small files, and no real network: the test app made its files itself.
- macOS's File Provider service crashed twice during the tests, set off by another test on the same Mac, and restarted by itself. The first time was seconds after signing in again, so that test's timing may be off. That the files came back without a click still holds, and the one-minute rounds were also measured later, without a crash. The second changed nothing measurable.
- No other product was run. Most web pages were read through a tool that returns extracts.
- Google's, Synology's, Resilio's and Tresorit's own pages say too little, or couldn't be read.
