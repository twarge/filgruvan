# Which Apple technologies to adopt

A study from 22 December 2026, of `main` at commit `b8d1821`. Since then the owner has decided on the Mac App Store, and most of the list below is built. The sections say what came of it.

## The answer

| | What | What people notice | State |
|---|---|---|---|
| 1 | [**Get into the Mac App Store**](#1-get-into-the-mac-app-store) | The app opens on any Mac, and updates by itself | To do. Needs the owner's Apple account |
| 2 | [**Finder alerts for shared folders**](#2-finder-alerts-for-shared-folders) | "People this folder is shared with will see it. Move?" *before* it happens | Built. Not seen in Finder yet |
| 3 | [**Notifications**](#3-notifications) | "Anna shared *Plans* with you", "3 files aren't synced" | Built. Not seen on a real Mac yet |
| 4 | [**Thumbnails for files that aren't downloaded**](#4-thumbnails) | Pictures and first pages in Finder, in place of blank icons, and on the web | Built. Seen on iPad, not in Finder yet |
| 5 | [**An iPhone and iPad app**](#5-an-iphone-and-ipad-app), for the Files app | Their files on the phone | Built. Tried in the simulator, not on a device |
| 6 | [**Desktop & Documents**](#6-desktop--documents) | Both folders are in Filgruvan and on every Mac | Built, off by default. **Not tried with real folders** |
| 7 | [**Siri, Shortcuts and search**](#7-siri-shortcuts-and-search) | Find and open any file from Spotlight or by voice, on the iPhone too | Actions built, tried in Shortcuts on a simulated iPhone, not by voice or on a Mac yet |

**On the Mac, push notifications from Apple aren't worth it.** The standing connection does the job. On an iPhone the extension holds one while someone looks at the files, which does [without push](#push-who-holds-the-key) as well.

**No technology was found for the three known limits.** See [below](#the-known-limits).

Sizes are estimates, in lines of code with tests, from before anything was built. Labels in this study:

| Label | Meaning |
|---|---|
| **Tested** | Tried here, with made-up files, on macOS 27.2.1 |
| **Read** | In Apple's documentation, the headers of the macOS 27.3 SDK, or source code. Not run |
| **Reported** | Others say so. Not checked here |

## The main steps

### 1. Get into the Mac App Store

**Now** (tested, by looking at a build made with `make app`): it is signed with an *Apple Development* certificate. It runs only on the Macs that its profile names, for at most a year.

The store does away with the rest of what the first version of this study asked for: no *Developer ID* certificate, no notarising by hand, no Sparkle. Updates come [only through the store](https://developer.apple.com/app-store/review/guidelines/#2.4.5) (read).

**From the owner's Apple account:**

- Membership in the Apple Developer Program, $99 a year.
- An *Apple Distribution* certificate, and store profiles for the app and its extension. Xcode can make both.
- A record in App Store Connect. One record can hold the Mac, iPhone and iPad app, as they share a bundle ID.
- A name for the store, of [at most 30 characters](https://developer.apple.com/app-store/review/guidelines/#2.3.7). It stays *Filgruvan*, while people see *Filer* on their devices. The guidelines ask that an app's name and icons [be similar](https://developer.apple.com/app-store/review/guidelines/#2.3.8), and developers [report](https://developer.apple.com/forums/thread/762189) that apps were sent back because the two names differed too much. A name with both in it, such as "Filgruvan Filer", would answer that. "Filer" alone is taken.
- Screenshots, a description, and the public address of a privacy policy.
- A server that Apple's reviewers can reach, with [an account for them](https://developer.apple.com/app-store/review/guidelines/#2.1). Sign-in is by passkey only, so they need a way to get one, such as a Pocket ID sign-up link or one-time code. **This is the likeliest thing to hold up the review.** Use a server of its own with made-up files.

**Still to do in the app:**

| What | Why | Size |
|---|---|---|
| A privacy manifest, `PrivacyInfo.xcprivacy` | The app uses `UserDefaults` and the dates of files, for which Apple [wants a reason](https://developer.apple.com/documentation/technotes/tn3183-adding-required-reason-api-entries-to-your-privacy-manifest). Needed for iPhone; whether for the Mac too was not found | 30 lines |
| A link to the privacy policy | It has to be in the app as well (reported) | 5 lines |
| A script that archives and uploads | | 30–60 lines |

**The Mac store's own rules** (read, 2.4.5): the app has to be in the sandbox, start at login only if someone asks for it, and add no code later. It does all of that already.

**What the developer collects:** nothing. Files go to a server that the user or their organisation runs. Apple's [definition](https://developer.apple.com/app-store/app-privacy-details/) speaks of data that the developer can access, but doesn't mention such servers.

**Risks:** Moving from the development build to the store's may ask for sign-in or *Enable* again. After an update, macOS may go on running the old extension ([reported](https://developer.apple.com/forums/thread/729541)). Try both on a spare Mac. Fixes wait for a review, so the server has to go on working with older apps.

### 2. Finder alerts for shared folders

**Built** as below, also for a move from one shared folder to another, and with "Don't ask again". macOS's reading of the rules is not tried yet.

An extension can describe alerts in its `Info.plist`, under `NSFileProviderUserInteractions`. Finder shows them before it moves, copies, renames or deletes something. Apple's own example is moving a file into a shared folder (read, `NSFileProviderItem.h`). Proton uses them to protect its online documents (read, `Info.plist` of [mac-drive](https://github.com/ProtonDriveApps/mac-drive)). Nextcloud doesn't. No product was found that warns about shared folders this way.

| When someone | Finder says |
|---|---|
| Moves or copies something into a shared folder | People it is shared with will see it |
| Moves something out of one | They will no longer see it |
| Puts a shared folder in the Trash | It goes away for them too |

**Needed:**

- **Server:** nothing for these. Every item already says whether other people can see it (`shared`).
- **Extension:** `shared` in [`FileItem`](../mac/Sources/Files/FileItem.swift)'s `userInfo`, as `share` is now. The rest is rules in [`project.yml`](../mac/project.yml).
- **Later:** for a move from one shared folder to another, the server must also say which share an item is in. "Don't ask again" needs [a little code](https://developer.apple.com/documentation/fileprovider/nsfileprovideruserinteractionsuppressing).
- **macOS:** 11 for the alerts, 12 for "don't ask again". No entitlement, no account, no review.

**Privacy and FIPS:** nothing leaves the Mac.

**Risks:** Too many alerts teach people to click them away, so only ask where the audience changes. The Terminal and other programs may not show them: treat them as a courtesy, not as protection. The server's rules stay.

**To try it cheaply:** a test app with its own IDs, and two made-up shared folders. That needs one click on *Enable*. Not tried here.

### 3. Notifications

**Built**, all five, and one that suggests Desktop & Documents where the server wants that. None names a file. People turn them off under *Account…*.

These are [local](https://developer.apple.com/documentation/usernotifications): the running app shows them. Apple's servers have no part in it.

| Notification | Where it comes from |
|---|---|
| Someone shared a folder with you | A new shared folder at the top, which the app can notice |
| Files haven't synced, and why | [`Pending`](../mac/Sources/App/Pending.swift) knows already. Only after some minutes, and once |
| Two people changed a file; both were kept | The extension, which makes the copy and would have to tell the app |
| The server signed you out | [`Sync`](../mac/Sources/App/Sync.swift) knows already |
| Many files were deleted, with *Put Them Back* | In place of the window that [`Deletions`](../mac/Sources/App/Deletions.swift) opens. The window should stay for people who don't allow notifications |

**Needed:** the user's permission, once. Best asked when there is first something to say. No entitlement, any supported macOS. The server probably needs no change (not tried).

**Privacy and FIPS:** names of people and files can show on a locked screen. Leave file names out by default, and name only the folder in "shared with you".

**Leave out:** a notice for every changed file. Nobody wants those from a shared folder.

### 4. Thumbnails

**Built** as designed below, for Finder, the Files app and the web. The database version stayed the same, since the new table is simply added.

The extension can give macOS [small pictures](https://developer.apple.com/documentation/fileprovider/nsfileproviderthumbnailing) of files that aren't on the Mac. macOS keeps them until the file changes (read; macOS 11, iOS 16). Nextcloud does this. Proton doesn't (read). Microsoft tells people with missing thumbnails to keep the files downloaded, and Dropbox users complain of them (reported).

**Design:** the Mac that uploads a file makes its picture, and sends it along.

- The server, which holds the keys, then never has to open images or PDFs from users. Those readers are where security holes tend to be.
- It covers every kind of file that the Mac can show, not just what a library on Linux knows.
- Files uploaded in the browser have none, until a Mac has downloaded them.

**Tested:** macOS makes such pictures inside the sandbox, at 512 pixels, also for a file with a meaningless name if its type is given.

| File | Time | Size |
|---|---|---|
| Photo, 12 megapixels | 62 ms | 58 KB |
| PDF, 40 pages | 74 ms | 67 KB |
| `.rtfd` | 45 ms | 86 KB |
| `.docx` | 462 ms | 57 KB |
| `.stl` (3D) | 1.2 s | 1 KB |

This was in a small app, not in an extension, which may have less memory.

**Needed:**

- **Server:** a place for one picture per version, encrypted like the file, under the same access rules, gone when the version goes. One address to send it, one to get it.
- **Database:** a table more. It only adds, so it needs no new version.
- **Extension:** making, sending and fetching them. macOS asks for many at once.
- **Web:** pictures in folders and in the history, for little more.

**Privacy and FIPS:** the server encrypts them with AES-256-GCM as it does files. But macOS keeps the pictures it was given in a cache on the Mac, also for files that were never downloaded there. FileVault protects that cache; signing out of Filgruvan may not empty it. That is not checked.

**What it doesn't do:** the space bar still downloads the whole file, as far as could be found out.

### 5. An iPhone and iPad app

**Built:** sign-in, several servers, what is still to be sent, notifications while the app is open, and everything the Files app does. iOS makes people turn on the place once, under *Browse*. Signing out keeps what was never sent. Sharing with people and the history are still for the Mac and the web.

At first only what the Files app needs: sign in, see the spaces, open, save, share a link. No file browser of its own.

**What exists** (tested, by type-checking for iOS 18, not by running): of the 2,140 lines of the extension and its shared code, about 25 had to be set aside or changed. They are the parts that only a Mac has: AppKit, partial downloads, search, and details of the drive. One error was left, a [setting](../mac/Sources/Files/FileItem.swift) that has another name on iOS. More errors could hide behind it.

**Needed beyond that:** the app with sign-in and settings, a way to share and to see the history on a small screen, and a second set of tests.

| Question | Answer |
|---|---|
| How does it get to people? | App Store, or TestFlight for up to 10,000 people, where each build ends after 90 days. An organisation can also get a [private app](https://developer.apple.com/custom-apps/) through Apple Business Manager. All need review by Apple, with a working server and account |
| Without review? | Up to 100 registered iPhones a year |
| How does it hear of changes? | From the server, for as long as someone looks at the files, and at once when they come back. While nobody looks, only with [push](#push-who-holds-the-key) |
| Memory? | An extension may use little: 20 MB is reported. Files must be moved in small parts, as they are now (4 MiB) |
| FIPS? | The same system cryptography through CryptoKit. Whether Apple's certificates cover the iOS version in use must be checked then |
| Scanning paper? | Nothing to build: the Files app can save scans to other providers (reported). On a Mac, Finder has [*Import from iPhone*](https://support.apple.com/guide/mac-help/mchl9aebdc99/mac) |
| Photo backup? | Not at first, see [what to leave out](#what-to-leave-out) |

Of the iPhone apps whose code was read (Nextcloud, Proton, Seafile, ownCloud, OpenCloud, Cryptomator), only Seafile's uses the newer kind of extension that Filgruvan has. So there are few examples to learn from.

**To try it cheaply:** a bare app in the iPhone Simulator, with its own IDs, against a development server. That settles sign-in, browsing, opening and saving before anyone pays for the rest: roughly 300 lines.

### 6. Desktop & Documents

**Built**, for [macOS 15](https://developer.apple.com/documentation/fileprovider/nsfileprovidermanager/claimknownfolders(_:localizedreason:completionhandler:)). It takes a yes from three sides:

| Who | How |
|---|---|
| The server | `desktop_and_documents` in `filgruvan.toml`: `"off"`, `"allow"` or `"suggest"`. Off by default |
| The person | *Keep Desktop and Documents here* under *Account…*, on each Mac |
| macOS | Asks the person itself. iCloud must not have the folders |

macOS takes both folders or neither. They go into *My Files*, which only their owner can see, and all Macs of one person share them.

**Not tried with real folders**, as that would have moved those of the Mac this was built on. The tests use a stand-in for macOS. Apple's documentation doesn't say what happens to files already in the folders, when it starts or when it ends. A mistake here hits everything someone has. **Before a server allows it, try it with a separate macOS account or a spare Mac:**

1. Fill both folders, also with a large file, an app and a Git repository.
2. Turn it on. Is everything there, on the Mac and on the web?
3. Do the same on a second Mac, with files of the same names.
4. Turn it off, and sign out. Where are the files?
5. Go offline while files are being sent, then turn it off.

### 7. Siri, Shortcuts and search

**Today:**

| | Mac | iPhone and iPad |
|---|---|---|
| Files the device knows | macOS indexes them itself | iOS should as well. Not tried |
| Files it has never seen | From macOS 26, Spotlight asks the server, by name and [by contents](content-search.md) | Not in Spotlight: Apple has [no such search](https://developer.apple.com/documentation/fileprovider/nsfileprovidersearching) for iOS (read, SDK 27.3) |
| Words inside files | Only of downloaded files | Not tried |
| Siri, Shortcuts | Find, open, copy a link, sync status | The same |

**Built** (in [Actions.swift](../mac/Sources/App/Actions.swift) and [Finding.swift](../mac/Sources/App/Finding.swift), about 350 lines without tests), and what came of it:

- Tried in the Shortcuts app of a simulated iPhone: all four work. A file in a folder that the phone had never opened was found, downloaded and opened. Not tried: by voice, from Spotlight, on a Mac, on a device.
- The system lets people choose only from what an app suggests, not by name, except in the editor of the Shortcuts app. So two actions ask for a name themselves, and ask which file only if several match.
- Opening shows a program in Finder and never starts it, as anyone who shares a folder could have put it there. An app is a plain folder to the server, so folders are checked too.
- They need the device unlocked.

**Recommended, in this order:**

1. *Built.* **A few actions with App Intents, and files as an entity.** Find a file, open it, copy its link, and "Is everything synced?". The entity looks files up on the server when someone asks, so no list of names has to sit on the device. This gives most on the iPhone, where the server can't be searched otherwise except on the web. One set of code for both. 250–400 lines. Shortcuts can pass results on to Apple's or other models, but only if the user builds that.
2. *Built since, in a simpler way:* the server keeps [one ordered index](../server/src/db.rs) of the names, and a search takes at most 40 ms among 500,000. **An index of names on the server**, once it is slow. A search now [reads every name](../server/src/model.rs) that the person may see. SQLite's FTS5 with its *trigram* tokenizer finds parts of words as well, but nothing shorter than three letters, so the present search has to stay for those. It is in the SQLite that the server is built with. Measure first, with as many files as are expected. 100–200 lines.
3. *Built since,* with another answer to the catch, and with the server taking out the text: [Searching what is in files](content-search.md). **Words inside files, only if people ask for it.** Also with FTS5. The Mac that uploads a file would take out its text, as it makes the thumbnail, so that the server never opens files from users. Results follow the same rules of access. **The catch:** files are encrypted on the server's storage. The index would hold their words readable in the database, unless that is encrypted too. 500–800 lines.

**Not** a copy of all names in each device's own index (Core Spotlight), and no search by meaning, see [what to leave out](#what-to-leave-out).

## Push: who holds the key

macOS and iOS can wake the extension through Apple's servers when something has changed ([read](https://developer.apple.com/documentation/fileprovider/using-push-notifications-to-signal-changes); macOS 10.15, iOS 11).

**The key belongs to whoever signs the app, not to whoever runs the server.**

- A push only reaches an app if it is sent with a key from the team that signed it. Apple's agreement forbids giving keys to others, but for service providers who act for you ([read](https://developer.apple.com/support/terms/apple-developer-program-license-agreement/)).
- Since February 2025 a key can be [limited to one app](https://developer.apple.com/news/?id=wy4tb0uo). It still can't be given to strangers.

So someone else who runs their own Filgruvan server has three choices:

| Choice | Who does it | What it costs |
|---|---|---|
| Build and sign the app themselves, with their own Apple account and key | [tsync](https://github.com/toots/tsync/blob/main/docs/spec/frontends/ios.md) | $99 a year, and the work |
| Send through a relay that the app's maker runs | [Nextcloud](https://github.com/nextcloud/notifications/blob/master/docs/push-v2.md), [Vaultwarden through Bitwarden](https://github.com/dani-garcia/vaultwarden/wiki/Enabling-Mobile-Client-push-notification), [Mattermost](https://docs.mattermost.com/deployment-guide/mobile/host-your-own-push-proxy-service.html) | A service to run for as long as the app lives, which sees which server has news and when |
| Do without | Filgruvan | The phone hears of changes only while someone looks |

**What Apple would learn:** the device, the time, the server's address, and an identifier that stands for the account. No names or contents of files. Filgruvan's identifier is a [hash](../mac/Sources/Shared/Account.swift) for accounts made lately, and the plain user ID for older ones. Authorities [can ask Apple](https://www.apple.com/legal/privacy/law-enforcement-guidelines-us.pdf) whose device it is.

**FIPS is no obstacle.** Apple's push servers accept TLS 1.3 with AES-256-GCM and P-384 or P-256 (tested), and the sender signs in with ECDSA on P-256. OpenSSL's FIPS module has all of these.

**On the Mac: no.** The app already runs from login and holds a connection to each server ([`Sync`](../mac/Sources/App/Sync.swift)). News arrives at once, Apple learns nothing, and any server works. Nextcloud's Mac app has a standing connection of its own or asks every 30 seconds, and Proton asks every 90 (read); neither uses push. The one gain would be news while the app is quit. How reliable push is then was not tested.

**For the iPhone app:** it is built without. iOS stops the app soon after it is out of sight, but has the extension run while the Files app shows one of its folders. So [the extension](../mac/Sources/Files/Listening.swift) holds the connection there, and tells iOS of each change. All of this was tried in the Simulator (iOS 27.3), not on a device:

- iOS asks about a folder only the first time someone opens it. After that it waits to be told, even if they leave the folder and come back.
- When iOS stops the extension, it cuts the connection. When someone looks again, the extension connects and hears what it missed, within a second.
- Each time iOS asks for changes, it lets the extension run for another ten seconds. With a change every second and nobody looking, it never stopped. So the extension tells of many changes less and less often, down to every 15 seconds. It then stopped 12 seconds after the Files app was closed.

Only what happens while nobody looks still needs push, such as notifications. If that is missed, the servers run by the app's own team can use its key. Build a relay only if others really use the app.

## Worth doing later

| What | What people notice | Needs | Size | When |
|---|---|---|---|---|
| **Managed settings** (MDM) | No server address to type, no *Enable* to click | The app reads a preset address from managed preferences. From macOS 26.4 the profile [`com.apple.fileproviderd`](https://developer.apple.com/documentation/devicemanagement/fileprovider) can turn the place in Finder on (read). Not for places made before the Mac was managed. OneDrive, Google and Nextcloud have such settings | 50–100 lines | If there are managed Macs |
| **Test mode** | Nothing | An entitlement for development builds lets tests make places in Finder [without the click](https://developer.apple.com/documentation/fileprovider/nsfileproviderdomain/testingmodes-swift.property) (read). Needs an App ID and profile made for it | 50–100 lines | When the tests in Finder become a burden. It would have helped every study so far |
| **Local network message** | "Filgruvan isn't allowed on your local network", not "can't reach the server" | macOS asks before an app may reach a server at a [local address](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy). With Nextcloud the extension was refused while the app was allowed ([reported](https://help.nextcloud.com/t/249883)) | 50 lines | When someone runs a server at home. Doesn't matter for servers on the internet |
| **Crash and hang reports** (MetricKit) | Better answers when something breaks | macOS 12. macOS gives the app its own reports. Let the user send them; don't do it silently | 80–150 lines | With more than a handful of users |
| **Other languages** | The app in their language | A string catalogue. Texts in the server and web too | 100 lines and the translations | When someone asks |
| **Accessibility check** | It works with VoiceOver and the keyboard | Some labels are there. Nobody has gone through the whole app | A day of testing | Before the store |
| **Drives on external disks** | A large space on another disk | macOS 15, encrypted APFS only. OneDrive and Dropbox (beta) have it, with [limits](https://help.dropbox.com/installs/mac-external-drive-support) | 200–300 lines | If disks fill up. *Keep downloaded* makes that likelier |
| **A widget or control** | Sync status on the desktop or in Control Center | A third program in the app. Controls: macOS 26 | 200 lines | Hardly worth it: the menu bar shows the same |
| **Last used date, and "Edited by"** | A useful *Recents*; who changed a file | The extension tells macOS. The server knows who | 30–60 lines | With other work on the extension. What Finder shows of it is not checked |

## What to leave out

| What | Why |
|---|---|
| **Telling Spotlight about every file**, Core Spotlight, search by meaning | From macOS 26, Spotlight already asks the server. An index of all names would sit on every Mac, Siri and Apple Intelligence may draw on it, and macOS [may download](https://developer.apple.com/documentation/fileprovider/replicated-file-provider-extension) such files to index them. On macOS 15 people search on the web |
| **Finder Sync** | For folders that aren't File Provider's. Nextcloud says macOS [runs only one of the two](https://docs.nextcloud.com/server/stable/user_manual/en/desktop/macosfileprovider.html) at a time |
| **Passkeys in the app itself, links that open the app** | Both tie the signed app to a fixed list of web addresses. Filgruvan's servers are anyone's. Passkeys already work, through the [system's sign-in window](../mac/Sources/App/AccountView.swift) |
| **Platform SSO** | Needs device management and an extension from the sign-in service. None was found for Pocket ID |
| **App Attest, Secure Enclave keys** | Prove that the app is genuine, or tie a session to a Mac. They add little: whoever has the session is the user, and it is already kept in the keychain of that one Mac |
| **End-to-end encryption with CryptoKit** | Another product. The web, previews, sharing and history all need a server that can read files. It would also have to do without X25519, HPKE and ML-KEM, which Apple's [certificate 5184](https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5184) for macOS 15 lists as not approved |
| **Automatic photo backup** | Apple's [upload service](https://developer.apple.com/documentation/photokit/uploading-asset-resources-in-the-background) needs the server's address built into the app, and full access to the photos. The first version from iOS 26.1 is already replaced in 27. It reportedly never runs with iCloud Photos on |
| **SharePlay, Shared with You, Apple's collaboration windows** | Made for links that open the app, and for editing together. *Share with…* does what is needed |
| **Live Activities** | On the Mac only from macOS 27.3. Finder shows progress |
| **Direct transfer between Macs** | Apple is retiring the [simple way](https://developer.apple.com/documentation/multipeerconnectivity). The other needs its own encryption, checked for FIPS, and a permission from each user. Dropbox doesn't offer it with File Provider either |
| **Background Tasks** | Doesn't exist on macOS |
| **Services menu, share sheet, Handoff, AirDrop, Focus filters, Apple Vision Pro** | Finder already covers the first ones for files in Filgruvan. Nothing was found that people would miss |

## Already done

The task named some of these as open. They are in the app:

- Parts of large files, and only what changed in packages ([`FilesExtension`](../mac/Sources/Files/FilesExtension.swift)).
- A symbol for shared folders, and whose they are.
- Sign-in through `ASWebAuthenticationSession`, so with passkeys.
- Swift Testing. There are no tests of the windows, and nothing runs the tests by itself.

## The known limits

| Limit | Finding |
|---|---|
| **"Filgruvan - Twinleaf" in Finder** | No setting for it was found in the headers or documentation. An app with a single drive shows only its own name (tested in an earlier study). The part in front is the app's *localized* display name (tested, by the name of the folder that macOS makes in `~/Library/CloudStorage`), so it can differ from the name in the store and by language. It is now *Filer*. macOS uses it only if the app's plain display name is the name of its file (tested), so that stays *Filgruvan*. Whether macOS renames the folders of drives that are already there after such an update wasn't tried, as renaming has crashed its file service. One small app per server would give exact names, but fixes them when it is built, and people must sign in and click *Enable* again. Not worth it |
| **Renaming a drive can crash macOS's file service** | Apple's fault, for Apple to mend. Report it with the crash logs through Feedback Assistant. An app can also [ask macOS to collect details](https://developer.apple.com/documentation/fileprovider/nsfileprovidermanager/requestdiagnosticcollection(for:errorreason:completionhandler:)) for Apple, but only on beta versions of macOS (read) |
| **macOS doesn't say who removed a download** | Nothing public says so, up to the 27.3 SDK. A command of Filgruvan's own, as on `claude/keep-downloaded`, stays the answer |

## All candidates

*Account* means something from Apple's developer site, such as a certificate, key or App ID.

| Candidate | From macOS | Server | Mac | Account | Reaches Apple | Verdict |
|---|---|---|---|---|---|---|
| Mac App Store | any | One for the review | little | Certificate, profiles, record | The app | **1** |
| Developer ID, notarisation, Sparkle | any | Downloads | scripts, app | Certificate, profiles | The app | Not with the store |
| Finder alerts | 11 | little | extension | – | – | **2**, built |
| Local notifications | any | – | app, extension | – | – | **3**, built |
| Thumbnails | 11 | yes | extension | – | – | **4**, built |
| iPhone and iPad app | iOS 18 | little | new app | App IDs, review | The app | **5**, built |
| Managed settings | any; 26.4 for *Enable* | – | app | – | – | Later, small |
| App Intents, Shortcuts | 13 | – | app | – | If the user passes it on | **7**, built |
| Test mode | 11.3 | – | tests | App ID, profile | – | Later, small |
| Desktop & Documents | 15 | a setting | app, extension | – | – | **6**, built, to be tried |
| Full-text index of names | – | yes | – | – | – | **7**, when slow |
| Words inside files | – | yes | extension | – | – | **7**, if asked for |
| External disks | 15 | – | app, extension | – | – | Later |
| MetricKit | 12 | – | app | – | – | Later |
| Languages, accessibility | any | texts | app | – | – | Later |
| Widgets, controls | 14 / 26 | – | new part | App ID | – | Hardly |
| Push for File Provider | 10.15 | yes | app, extension | Key | Device, time, server, account hash | Not on the Mac |
| Core Spotlight, search by meaning | 10.13 / 15 | yes | app, extension | – | Possibly, through Siri | No |
| Finder Sync | 10.10 | – | new part | – | – | No |
| Native passkeys, universal links | 12 | yes | app | App ID | Domain names | No |
| Platform SSO | 13 | – | – | – | – | No |
| App Attest | 11 | yes | app | App ID | Key and app | No |
| End-to-end encryption | any | all | all | – | – | No |
| Photo backup | iOS 26.1, macOS 27 | yes | new part | App ID | – | No |
| SharePlay, Shared with You | 12 / 13 | yes | app | App ID | Who takes part | No |
| Live Activities | 27.3 | yes | new part | App ID | – | No |
| Transfer between Macs | any | yes | app | – | – | No |

## What others use

Read in their source or on their own help pages, unless marked. "?" means that it couldn't be found out. SeaDrive's extension for Finder isn't in its public code.

| | Nextcloud | Proton Drive | Seafile, SeaDrive | Dropbox | OneDrive | Google Drive |
|---|---|---|---|---|---|---|
| Thumbnails without download, Mac | Yes | No | ? | Users miss them (reported) | Advises downloading (reported) | ? |
| Finder alerts | No | Yes, for its documents | ? | ? | ? | ? |
| Search of files never seen | No | No | ? | ? | ? | Yes, on macOS 26 |
| Desktop & Documents | No | No | ? | Yes, how isn't known | Yes, how isn't known | ? |
| External disks | No | No | ? | Beta | Yes | Not the cache |
| App Intents | Only for its widgets | No | None on iPhone | ? | ? | ? |
| Widgets on iPhone | Yes | No | No | Yes | Yes (reported) | Yes (reported) |
| Managed settings, Mac | Yes | None found | ? | None found | About 35 | Yes |
| Updates | Sparkle | Sparkle | Sparkle | Own | Own, and App Store | ? |

Versions read: nextcloud/desktop `d7c9d7e`, nextcloud/ios `77810c0`, ProtonDriveApps/mac-drive `cb70ece`, ios-drive `d8966b7`, haiwen/seafile-iOS `e892239`, seadrive-gui `f5f158e`, owncloud/ios-app `81caf4b`, opencloud-eu/ios `24b7e59`, cryptomator/ios `0d6f34b`.

**iCloud Drive and Synology Drive** gave too little to fill a column. Synology's pages came back without their text.

## Evidence

**Tested here:**

| Test | Result |
|---|---|
| Signature of an app made with `make app`, only looked at | Development certificate, `get-task-allow` in both programs, no notarisation, `spctl`: rejected. Profile for one Mac, one year |
| Does `get-task-allow` let any program read the app's memory? | Not in a simple attempt with a made-up program: refused with and without it. A real debugger was not tried |
| Push servers of Apple, `api.push.apple.com` and `api.sandbox.push.apple.com` | TLS 1.3 with AES-256-GCM or AES-128-GCM, P-256 or P-384. Only the connection: no key, nothing sent |
| Thumbnails in a sandboxed test app | [Above](#4-thumbnails). An unknown type fails |
| The extension's code for iOS 18 | [Above](#5-an-iphone-and-ipad-app). Checked by the compiler, not built or run |

**Read in the macOS 27.3 SDK:** `NSFileProviderItem.h` (alerts), `NSFileProviderReplicatedExtension.h` (thumbnails), `NSFileProviderDomain.h` (test modes), and the availability of each interface in the tables.

**Not tried:** alerts, notifications and thumbnails in a real place in Finder, which needs a click on *Enable*. Desktop & Documents with real folders. The iPhone app on a device. Siri by voice. An update from *Filgruvan* to *Filer* with drives in Finder.

## Still open

- What macOS does with the drives in Finder when the app's name changes with an update. Try it on a spare Mac first.
- Whether alerts also appear outside Finder, and whether macOS words them well.
- Which sizes of thumbnail Finder asks for, how many at once, and whether signing out clears them.
- What macOS does with the files in Desktop and Documents, when it starts and when it ends.
- Whether the move to the store's build keeps the sign-in and the place in Finder, and whether an update restarts the extension.
- How well Apple's push works for a Mac whose app is quit. Apple says only that too many are held back, not how many.
- Whether a given device management service passes on the settings from macOS 26.4.
- FIPS on macOS 26 and 27: Apple's modules for them were not yet certified. Those for macOS 15 are.
- What the closed products use inside.

## Decisions for the owner

**Made:** Mac App Store. Apache License 2.0, so anyone may build the app and run a server. Steps 2 to 5. Desktop & Documents, with a switch in the app and a say for the server. Siri and Shortcuts. People see *Filer*. The store, website and repository say *Filgruvan*.

**Open:**

1. **The name in the store:** *Filgruvan* alone and risk that the review sends it back, or one with both names?
2. **The review:** which server and account do Apple's reviewers get, and how do they sign in without a passkey of their own?
3. **A privacy policy:** who writes it, and where is it?
4. **iPhone and iPad** in the store at the same time, or the Mac first? The Mac alone is less to get reviewed.
5. **Thumbnails:** is it fine that pictures of files stay in macOS's cache, also for files never downloaded there?
6. **Desktop & Documents:** who tries it, on which spare Mac?
7. **Push** for the iPhone, for news while nobody looks: none, only for one's own servers, or a relay for everyone's? Other people's servers can't use the app's key, and without a relay their own copy of the app would need its own Apple account.
8. **An App ID for test mode**, so that tests in Finder need no click.
