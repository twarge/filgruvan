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

1. Register both bundle IDs, each for iOS and macOS, with **App Groups** on. For
   `com.twarge.filgruvan` also turn on **iCloud**. It needs no container, as it
   only keeps [the addresses of servers](install.md#connect-another-server-or-account)
   in iCloud's key-value storage. Without this, Xcode refuses to sign the app. The
   first signed build does it by itself if Xcode may register things (`-allowProvisioningUpdates`).
2. Register `group.com.twarge.filgruvan` and select it on both. The Mac's group
   starts with the team's ID and needs no registering.
3. In App Store Connect choose *New App*: iOS and macOS, name **Filgruvan**,
   English (U.S.), bundle ID `com.twarge.filgruvan`, SKU `filgruvan`.
4. Pricing and Availability: free, all territories. Category: Productivity.

The app is called *Filer* on the device. That is only its display name. The
store's name has to be free, and "Filer" probably isn't.

## Once: secrets

`.github/workflows/app.yml` signs and uploads both apps. It works like the
`appstore.yml` of Twarge's other apps and uses the same secrets. They belong to
the twarge organization on GitHub, which shares them with this repository. Only
if one is replaced, or in a fork, do they have to be made again:

| Secret | What it is | Where it comes from |
| --- | --- | --- |
| `ASC_KEY_ID` | The API key's ID, 10 characters | App Store Connect › Users and Access › Integrations › App Store Connect API. The key needs the *Admin* role, or Apple doesn't let it sign |
| `ASC_ISSUER_ID` | The issuer's ID, a UUID | The same page, above the keys |
| `ASC_KEY_P8` | The text of `AuthKey_….p8`, not in base64 | Downloaded when the key is made, and only then |
| `BUILD_CERTIFICATE_BASE64` | An *Apple Development* certificate of team 257KW9ZJFP with its private key, as a `.p12` in base64 | Keychain Access › My Certificates › Export, then `base64 -i FILE` |
| `P12_PASSWORD` | The password of that `.p12` | Chosen when exporting it |

There is no certificate or profile for the store among them. With the API key,
Xcode signs with a certificate that Apple keeps, and makes the profiles for the
apps and their extensions.

The workflow runs on the organization's `xcode-27` runners, which this repository
may use.

## Each release

1. Choose a version above the last one in the store and push a tag with it. One
   tag is for the Mac, iPhone and iPad together:

   ```bash
   git tag app-v1.0.0 && git push origin app-v1.0.0
   ```

   The version comes from the tag, not from `mac/project.yml`. The workflow runs
   the tests, archives and signs the app for the Mac and then the one for iPhone
   and iPad, and uploads each to App Store Connect. The build number comes from
   the workflow and always goes up.
2. If one of the two fails, run the failed jobs again. The other one stays as it is.
3. Once Apple has processed the builds, choose each on its platform's version page
   in App Store Connect and submit them for review. The workflow doesn't do that.

Each change to `mac/` on `main` or in a pull request is tested and archived for
both too, without signing. To try the signing as well, run *Apps* by hand under
Actions with *sign* ticked. That uploads nothing, but Xcode may register
identifiers and make profiles in the developer account.

Don't archive the real scheme on a Mac where the app is in use. Archiving
registers the new copy with macOS, which may then prefer its extension.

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

The apps encrypt only with what the system provides: TLS through URLSession, the
Keychain, and CryptoKit for checksums and for files from an office cache, which
come sealed with AES-GCM. They have no other libraries. So the owner declared, on
2026-12-25, that they use no encryption that needs documents:
`ITSAppUsesNonExemptEncryption` is `false` in both, and App Store Connect doesn't
ask about each build. If it asks anyway, the answer is "None of the algorithms
mentioned above".

Decide this again before the apps get any encryption that isn't Apple's. It isn't
legal advice.

## App Privacy

**Data Not Collected.** Files and names go to the server the user chose, which
Twarge doesn't run. The addresses of servers go to the person's own iCloud, where
Twarge can't see them. No tracking. `mac/Support/PrivacyInfo.xcprivacy` says the same, and why the app for
iPhone and iPad uses its settings and the dates of files. Apple wants that from it,
but not from the Mac app.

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
- **The identifiers and the app record** above.
- **A link to the privacy policy** in both apps. The guidelines
  [ask for one](https://developer.apple.com/app-store/review/guidelines/#5.1.1)
  there as well as in the store.
- **A name that fits.** The store would say *Filgruvan* and the device *Filer*. The
  guidelines want the two to be
  [similar](https://developer.apple.com/app-store/review/guidelines/#2.3.8).
  "Filgruvan Filer" in the store would answer that.
