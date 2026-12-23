# Which Apple technologies to adopt

A study from 22 December 2026, of `main` at commit `b8d1821`. Nothing here is built.

## The answer

Do these, in this order:

| | What | What people notice | Why now | Size |
|---|---|---|---|---|
| 1 | [**Sign for distribution and notarise**](#1-sign-for-distribution-and-notarise), then updates | The app opens on any Mac, and keeps working | `make app` makes a development build. It runs only on Macs registered with the developer's team, for at most a year. Everything else depends on this | 50–150 lines of scripts, and a certificate. Updates: 100–200 more |
| 2 | [**Finder alerts for shared folders**](#2-finder-alerts-for-shared-folders) | "People this folder is shared with will see it. Move?" *before* it happens | Folders can now be shared, and one drag changes who sees a file. macOS does the work | 60–120 lines, mostly settings |
| 3 | [**Notifications**](#3-notifications) | "Anna shared *Plans* with you", "3 files aren't synced" | Today people find out only by looking in the menu | 150–300 lines |
| 4 | [**Thumbnails for files that aren't downloaded**](#4-thumbnails) | Pictures and first pages in Finder, in place of blank icons | The biggest visible gap in Finder. The web can use them too | 400–600 lines, with a database change |
| 5 | [**An iPhone and iPad app**](#5-an-iphone-and-ipad-app), for the Files app only at first | Their files on the phone | The biggest gap of all, and most of the code exists. Start with a trial, then decide | 1,500–3,000 lines, App Store review, probably push |

1 to 3 are small. 4 is a middling piece of work. 5 is a project of its own, and needs a decision first.

**On the Mac, push notifications from Apple aren't worth it.** The standing connection does the job. On an iPhone there is no such connection, so there the question [comes back](#push-who-holds-the-key).

**No technology was found for the three known limits.** See [below](#the-known-limits).

Sizes are estimates, in lines of code with tests. Labels in this study:

| Label | Meaning |
|---|---|
| **Tested** | Tried here, with made-up files, on macOS 27.2.1 |
| **Read** | In Apple's documentation, the headers of the macOS 27.3 SDK, or source code. Not run |
| **Reported** | Others say so. Not checked here |

## What to do next

### 1. Sign for distribution and notarise

**Now** (tested, by looking at a build made with `make app`): it is signed with an *Apple Development* certificate and isn't notarised. macOS's own check, `spctl`, rejects it. Its profile names the Macs it may run on, and ends after a year. Both programs in it carry `get-task-allow`, which is meant for debugging; Apple [refuses to notarise](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution) such an app (read).

**Needed:**

- A *Developer ID Application* certificate, and Developer ID profiles for the app and the extension. Profiles are needed because both use a [keychain group](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles). An account holder must make them. The $99 a year for the Apple Developer Program covers it.
- A script that archives, signs, sends the app to Apple with `notarytool`, and staples the answer to it. No person at Apple reviews it.
- File Provider needs [no special permission](https://developer.apple.com/help/account/reference/supported-capabilities-macos/) from Apple for this (read).

**Privacy and FIPS:** Apple gets the app, no user data. Nothing changes in the cryptography.

**Then choose how the app reaches people, and how it is updated:**

| Way | Good for | Against |
|---|---|---|
| Device management (MDM) | Managed Macs. It can also allow the place in Finder by itself, see [managed settings](#worth-doing-later) | Only for them |
| [Sparkle](https://sparkle-project.org/documentation/sandboxing/), as Nextcloud, Proton and SeaDrive have (read) | Everyone else. Updates by themselves | Its Ed25519 check is its own code, not the system's FIPS module. Apple's signature is checked as well. Needs a place for the downloads and a key to guard |
| Mac App Store | People who look there | Review, with a working server and account for the reviewer. Slower fixes |

**Advice:** MDM where there is one, and Sparkle for the rest. Leave out the store.

**Risks:** Moving from the development build to the new one may ask for sign-in or *Enable* again. After an update, macOS may go on running the old extension ([reported](https://developer.apple.com/forums/thread/729541)). Try both on a spare Mac.

### 2. Finder alerts for shared folders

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
- **Database:** a new version. The branches `claude/file-timeline-fa3a08` and `claude/keep-downloaded` **both** use version 5 already, so this comes after they are merged.
- **Extension:** making, sending and fetching them. macOS asks for many at once.
- **Web:** pictures in folders and in the history, for little more.

**Privacy and FIPS:** the server encrypts them with AES-256-GCM as it does files. But macOS keeps the pictures it was given in a cache on the Mac, also for files that were never downloaded there. FileVault protects that cache; signing out of Filgruvan may not empty it. That is not checked.

**What it doesn't do:** the space bar still downloads the whole file, as far as could be found out.

### 5. An iPhone and iPad app

At first only what the Files app needs: sign in, see the spaces, open, save, share a link. No file browser of its own.

**What exists** (tested, by type-checking for iOS 18, not by running): of the 2,140 lines of the extension and its shared code, about 25 had to be set aside or changed. They are the parts that only a Mac has: AppKit, partial downloads, search, and details of the drive. One error was left, a [setting](../mac/Sources/Files/FileItem.swift) that has another name on iOS. More errors could hide behind it.

**Needed beyond that:** the app with sign-in and settings, a way to share and to see the history on a small screen, and a second set of tests.

| Question | Answer |
|---|---|
| How does it get to people? | App Store, or TestFlight for up to 10,000 people, where each build ends after 90 days. An organisation can also get a [private app](https://developer.apple.com/custom-apps/) through Apple Business Manager. All need review by Apple, with a working server and account |
| Without review? | Up to 100 registered iPhones a year |
| How does it hear of changes? | Only when someone opens the folder, unless there is [push](#push-who-holds-the-key) |
| Memory? | An extension may use little: 20 MB is reported. Files must be moved in small parts, as they are now (4 MiB) |
| FIPS? | The same system cryptography through CryptoKit. Whether Apple's certificates cover the iOS version in use must be checked then |
| Scanning paper? | Nothing to build: the Files app can save scans to other providers (reported). On a Mac, Finder has [*Import from iPhone*](https://support.apple.com/guide/mac-help/mchl9aebdc99/mac) |
| Photo backup? | Not at first, see [what to leave out](#what-to-leave-out) |

Of the iPhone apps whose code was read (Nextcloud, Proton, Seafile, ownCloud, OpenCloud, Cryptomator), only Seafile's uses the newer kind of extension that Filgruvan has. So there are few examples to learn from.

**To try it cheaply:** a bare app in the iPhone Simulator, with its own IDs, against a development server. That settles sign-in, browsing, opening and saving before anyone pays for the rest: roughly 300 lines.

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
| Do without | | The phone hears of changes when someone looks |

**What Apple would learn:** the device, the time, the server's address, and an identifier that stands for the account. No names or contents of files. Filgruvan's identifier is a [hash](../mac/Sources/Shared/Account.swift) for accounts made lately, and the plain user ID for older ones. Authorities [can ask Apple](https://www.apple.com/legal/privacy/law-enforcement-guidelines-us.pdf) whose device it is.

**FIPS is no obstacle.** Apple's push servers accept TLS 1.3 with AES-256-GCM and P-384 or P-256 (tested), and the sender signs in with ECDSA on P-256. OpenSSL's FIPS module has all of these.

**On the Mac: no.** The app already runs from login and holds a connection to each server ([`Sync`](../mac/Sources/App/Sync.swift)). News arrives at once, Apple learns nothing, and any server works. Nextcloud's Mac app has a standing connection of its own or asks every 30 seconds, and Proton asks every 90 (read); neither uses push. The one gain would be news while the app is quit. How reliable push is then was not tested.

**For an iPhone app:** begin without. If it is missed, the servers run by the app's own team can use its key. Build a relay only if others really use the app.

## Worth doing later

| What | What people notice | Needs | Size | When |
|---|---|---|---|---|
| **Managed settings** (MDM) | No server address to type, no *Enable* to click | The app reads a preset address from managed preferences. From macOS 26.4 the profile [`com.apple.fileproviderd`](https://developer.apple.com/documentation/devicemanagement/fileprovider) can turn the place in Finder on (read). Not for places made before the Mac was managed. OneDrive, Google and Nextcloud have such settings | 50–100 lines | With step 1, if there are managed Macs |
| **A few actions for Shortcuts and Spotlight** (App Intents) | "Copy Filgruvan link", "Browse history", "Is everything synced?" from Spotlight or a shortcut | macOS 13; run from Spotlight on 26. No entitlement. Shortcuts can pass results on to Apple's or other models, but only if the user builds that | 150–250 lines | Any time. Few products have them, so don't expect many to miss them |
| **Desktop & Documents** | Both folders are in Filgruvan and on every Mac, as with iCloud | [macOS 15](https://developer.apple.com/documentation/fileprovider/nsfileprovidermanager/claimknownfolders(_:localizedreason:completionhandler:)). Only both together, with the user's consent, and a way back. iCloud's must be off. No product was found that surely uses it | 200–400 lines, much more testing | After *keep downloaded*, and once the app has run for some months. A mistake here hits everything someone has |
| **Test mode** | Nothing | An entitlement for development builds lets tests make places in Finder [without the click](https://developer.apple.com/documentation/fileprovider/nsfileproviderdomain/testingmodes-swift.property) (read). Needs an App ID and profile made for it | 50–100 lines | When the tests in Finder become a burden. It would have helped every study so far |
| **Local network message** | "Filgruvan isn't allowed on your local network", not "can't reach the server" | macOS asks before an app may reach a server at a [local address](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy). With Nextcloud the extension was refused while the app was allowed ([reported](https://help.nextcloud.com/t/249883)) | 50 lines | When someone runs a server at home. Doesn't matter for servers on the internet |
| **Crash and hang reports** (MetricKit) | Better answers when something breaks | macOS 12. macOS gives the app its own reports. Let the user send them; don't do it silently | 80–150 lines | With more than a handful of users |
| **Other languages** | The app in their language | A string catalogue. Texts in the server and web too | 100 lines and the translations | When someone asks |
| **Accessibility check** | It works with VoiceOver and the keyboard | Some labels are there. Nobody has gone through the whole app | A day of testing | With step 1 |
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
| **"Filgruvan - Twinleaf" in Finder** | No setting for it was found in the headers or documentation. An app with a single drive shows only its own name (tested in an earlier study). One small app per server would give exact names, but fixes them when it is built, and people must sign in and click *Enable* again. Not worth it |
| **Renaming a drive can crash macOS's file service** | Apple's fault, for Apple to mend. Report it with the crash logs through Feedback Assistant. An app can also [ask macOS to collect details](https://developer.apple.com/documentation/fileprovider/nsfileprovidermanager/requestdiagnosticcollection(for:errorreason:completionhandler:)) for Apple, but only on beta versions of macOS (read) |
| **macOS doesn't say who removed a download** | Nothing public says so, up to the 27.3 SDK. A command of Filgruvan's own, as on `claude/keep-downloaded`, stays the answer |

## All candidates

*Account* means something from Apple's developer site, such as a certificate, key or App ID.

| Candidate | From macOS | Server | Mac | Account | Reaches Apple | Verdict |
|---|---|---|---|---|---|---|
| Developer ID, notarisation | any | – | scripts | Certificate, profiles | The app | **1** |
| Sparkle | any | Downloads | app | – | – | **1**, second part |
| Finder alerts | 11 | – | extension | – | – | **2** |
| Local notifications | any | probably – | app, extension | – | – | **3** |
| Thumbnails | 11 | yes | extension | – | – | **4** |
| iPhone and iPad app | iOS 18 | little | new app | App IDs, review | The app | **5**, trial first |
| Managed settings | any; 26.4 for *Enable* | – | app | – | – | Later, small |
| App Intents, Shortcuts | 13 | – | app | – | If the user passes it on | Later, small |
| Test mode | 11.3 | – | tests | App ID, profile | – | Later, small |
| Desktop & Documents | 15 | – | app, extension | – | – | Later |
| External disks | 15 | – | app, extension | – | – | Later |
| MetricKit | 12 | – | app | – | – | Later |
| Languages, accessibility | any | texts | app | – | – | Later |
| Widgets, controls | 14 / 26 | – | new part | App ID | – | Hardly |
| Push for File Provider | 10.15 | yes | app, extension | Key | Device, time, server, account hash | Not on the Mac |
| Mac App Store | any | – | – | Review | The app | No |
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

**Not tried:** alerts, notifications and thumbnails in a real place in Finder. Each new test app there needs a click on *Enable*, and nothing in the ranking hung on it.

## Still open

- Whether alerts also appear outside Finder, and whether macOS words them well. To be tried first in step 2.
- Which sizes of thumbnail Finder asks for, how many at once, and whether signing out clears them.
- Whether the move to a Developer ID build keeps the sign-in and the place in Finder, and whether an update restarts the extension.
- How well Apple's push works for a Mac whose app is quit. Apple says only that too many are held back, not how many.
- Whether a given device management service passes on the settings from macOS 26.4.
- FIPS on macOS 26 and 27: Apple's modules for them were not yet certified. Those for macOS 15 are.
- What the closed products use inside.

## Decisions for the owner

1. **A Developer ID certificate**, and who makes and keeps it. Then: device management, Sparkle or both?
2. **Notifications:** which ones, and may they name files?
3. **Thumbnails:** is it fine that pictures of files stay in a cache on each Mac, also for files never downloaded there?
4. **An iPhone app:** wanted at all, and for whom? That decides between App Store, private app and TestFlight.
5. **If so, push:** none, only for one's own servers, or a relay for everyone's?
6. **Other people's servers:** decided. Filgruvan has the Apache License 2.0, so anyone may build it and run it. Without a relay, their copies of an iPhone app would need their own Apple account and key for push.
7. **Desktop & Documents:** decided: yes, if possible. The switch is in the app, as macOS wants the person's consent on each Mac; the server says whether it is allowed or suggested.
8. **An App ID for test mode**, so that tests in Finder need no click.
