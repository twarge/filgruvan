# App Store submission

Nothing has been submitted yet. This page has the texts, the answers and the
pictures, and [what is still missing](#still-needed). It follows
[Wye's page](https://github.com/twarge/wye/blob/main/docs/app-store.md).

One app record serves both platforms, as the Mac app and the iPhone and iPad app
have the same bundle ID. Only the apps go in the store. The server and the Linux
client don't.

## Once: identifiers

In Certificates, Identifiers & Profiles, for team 257KW9ZJFP:

| Target | Bundle ID | Platform | App group |
| --- | --- | --- | --- |
| Filgruvan | `com.twarge.filgruvan` | macOS | `257KW9ZJFP.com.twarge.filgruvan` |
| Files | `com.twarge.filgruvan.files` | macOS | the same |
| Phone | `com.twarge.filgruvan` | iOS | `group.com.twarge.filgruvan` |
| PhoneFiles | `com.twarge.filgruvan.files` | iOS | the same |

1. Register both bundle IDs, each for iOS and macOS, with **App Groups** on.
2. Register `group.com.twarge.filgruvan` and select it on both. The Mac's group
   starts with the team's ID and needs no registering.
3. In App Store Connect choose *New App*: iOS and macOS, name **Filgruvan**,
   English (U.S.), bundle ID `com.twarge.filgruvan`, SKU `filgruvan`.
4. Pricing and Availability: free, all territories. Category: Productivity.

The app is called *Filer* on the device. That is only its display name. The
store's name has to be free, and "Filer" probably isn't.

## Each release

1. Set `MARKETING_VERSION` in `mac/project.yml` and run `xcodegen` in `mac`.
2. In Xcode, archive the *Filgruvan* scheme for the Mac and the *Phone* scheme
   for iOS, and upload both.
3. Choose the builds on each platform's version page and submit them.

## Texts

**Subtitle** (30 characters at most)

> Your files, on your own server

**Promotional text** (170 at most)

> Keep your team's files on a server of your own and open them in Finder and the Files app. Free and open source.

**Description**

> Filgruvan connects your Mac, iPhone and iPad to a file server that you or your organization runs. Your files appear in Finder and in the Files app, and download when you open them.
>
> You need the address of a Filgruvan server and an account on it. The server is free and open source, and you can run it on a Mac, a Linux machine or a rented server.
>
> ON THE MAC
> • Your files are in Finder's sidebar, with their previews, tags and Trash.
> • Keep folders downloaded on all your Macs, for work without a connection.
> • Browse a folder as it looked before a change and bring back what you need.
> • See who changed a file and when, and restore an earlier version.
> • Share a folder with people or groups, to view or to edit.
>
> ON IPHONE AND IPAD
> • Your files are a location in the Files app. Other apps can open them and save there.
> • Copy a link to a file for people who can open it.
>
> EVERYWHERE
> • When two people save the same file at once, both versions are kept.
> • Connect several servers side by side.
> • Find, open and link to files with Siri and Shortcuts.
> • Sign in with a passkey. There is no password to remember.
>
> The app talks only to the servers you add. It has no analytics and no ads.

**Keywords** (100 characters at most)

> file sync,file server,self-hosted,NAS,cloud drive,share folder,version history,backup,team files

**Support URL** `https://github.com/twarge/filgruvan/issues`, **marketing URL**
`https://twarge.com/filgruvan/`, **privacy policy** `https://twarge.com/privacy/`,
**copyright** `2026 Twarge LLC`.

## Screenshots

`scripts/screenshots.sh --install` makes them all with a made-up architecture
studio on a server of its own, light and dark, and puts them in
`docs/screenshots/`. The script says what each kind needs. The sizes for the
store come from `scripts/prepare-app-store-screenshots.py` in twargeweb, out of
the copies there:

| Platform | Size | Which |
| --- | --- | --- |
| Mac | 2880 × 1800, 2560 × 1600, 1440 × 900 or 1280 × 800 | History, Timeline, Share, Status |
| iPad 13" | 2064 × 2752 | A project folder |
| iPhone 6.3" | 1206 × 2622 | A project folder, the app |

Leave out the pictures of the web interface. The store wants the app itself.

## Review notes

> Filgruvan is a client for a file server that the user or their organization runs. It does nothing without one, so we have set one up for you with sample files.
>
> Server address: REPLACE
> Signing in: REPLACE
>
> On the Mac, open the app from the menu bar, enter the address, sign in and click Enable when Finder asks. The files are in Finder's sidebar under Locations.
>
> On iPhone and iPad, enter the address and sign in. Then open the Files app, tap Browse, tap Filer and choose Turn On. iOS asks this once, for every app that adds a location.
>
> The app shows files through a File Provider extension. It connects only to the servers the user adds, and to a cache in the same office if that server names one. That is why the Mac app may ask for access to the local network.
>
> Accounts are made by the server's administrator, not in the app. The app collects no data and has no analytics or advertising. It is free and open source under the Apache License 2.0.

## Export compliance

The app encrypts only with what the system provides: TLS through URLSession, the
Keychain, and CryptoKit for checksums and for recognising an office cache. That
points to the exemption for encryption limited to the operating system, and to
`ITSAppUsesNonExemptEncryption` set to `false`. The owner decides this. It isn't
legal advice.

## App Privacy

**Data Not Collected.** Files and names go to the server the user chose, which
Twarge doesn't run. No tracking.

Twarge's privacy policy says that its apps have no user accounts and never upload
documents to anyone. That needs a sentence for Filgruvan, whose files go to the
user's own server, under an account there.

## Age rating

None or No to every question, except the one about content that users share with
each other: people on one server can share files. Say that it is a private server
and that there is no public place in the app.

## Still needed

- **A server for the reviewers**, with sample files. Signing in takes a passkey,
  which they can't have. Find out whether a one-time code from Pocket ID is
  enough, and keep it valid for the length of a review.
- **A privacy manifest** (`PrivacyInfo.xcprivacy`) in the app and the extension
  for iOS. They use `UserDefaults`, their own (CA92.1) and the app group's
  (1C8F.1), and look at the free disk space (E174.1).
- **`ITSAppUsesNonExemptEncryption`** in the apps' Info.plists, once decided.
- **The identifiers and the app record** above.
- **A workflow that uploads**, like Wye's `appstore.yml`, or two archives by hand.
