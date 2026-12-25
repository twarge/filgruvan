# Public links

How links for anyone work, and why. The choices marked **[choice]** are the user's to confirm; what is built follows the recommendation. The last part is about sharing with another Filgruvan server, which isn't built.

## In short

- Whoever may share a file or folder can make a link to it. Anyone who has the link sees and downloads it as it is at that time, without an account.
- A link can have a password and an end. It can be changed, turned off, or given a new address.
- **[choice]** They are **off** until an administrator switches them on under *Public links*. Administrators can also demand a password or an end, see all links and turn off any.
- Visitors can't change or upload anything, and see no names of people, no older versions and nothing outside of what the link is to.

## What others offer

From their help pages as search engines summarize them, December 2026. A dash means that nothing was found, not that it doesn't exist.

| | Dropbox | Google Drive | OneDrive, SharePoint | Box | Nextcloud |
|---|---|---|---|---|---|
| Who can open one | Anyone, or the team | Anyone, the organization, or people by name | Anyone, the organization, or people by name | Anyone, the company, or people in the folder | Anyone; people by name with a share |
| Password | Paid plans | None of its own | Yes | Yes | Yes |
| End | Yes | For people by name; for links – | Yes | Yes | Yes |
| View without download | Yes, but it "doesn't prevent" saving | Yes, not a security boundary | Yes | Yes | Yes, only hides the button |
| Limit on downloads | – | – | – | – | Single files, off by default |
| Upload through a link | File requests, without an account | – | File requests | – | Yes, also without seeing what is there |
| Editing through a link | No, view only links | Yes | Yes | – | Yes |
| Who opened it | Guests without a name | – | – | Address and place, without a name | – |
| Administrators | Default, only the team | Who may share outside | Off, view only, longest time | Longest time, default | Off, password, end |

What was taken over:

| What | Taken over? | Why |
|---|---|---|
| Password, end, turning off | Yes | Everyone has them, apart from Google's password |
| A new address for the same link | Yes | For when the old one got to the wrong people. Password and label stay |
| Rules for the whole server | Yes: on or off, password, longest time | What administrators elsewhere set most |
| A label | Yes. Whoever may share the item sees it, visitors don't | Tells several links to one folder apart |
| How often it was opened | Yes, as a number and the last time | Nobody can know who it was. Addresses are only in the audit log |
| **[choice]** View without download | No | Whoever sees something can keep it. Dropbox, Google and Nextcloud say so themselves. A switch would promise too much |
| **[choice]** Limit on downloads | No | Only Nextcloud has it. An end does nearly the same. Browsers that load a film in parts, or programs that look at a link before a person does, would use it up |
| Upload into a folder | Later | It needs its own limits on space, a check on names, and a way to say who sent what. Not small |
| Editing | No | Changes by nobody in particular don't fit the history or the audit log |

## Who can make one

The same people who may [share](sharing.md#who-may-share):

| What | Who may make a link |
|---|---|
| A file, folder or package in *My Files* | Its owner |
| The same in a shared space | Those who can change the space |
| Something in a folder shared with you, to view or to edit | Nobody but its owner's side. Whoever only views something can't publish it |
| All of *My Files*, or a whole shared space | Nobody |
| A symbolic link | Nobody |
| Anything with a [label](labels.md), such as CUI | Nobody |

Only its maker can change a link. Others who may share the item see it, and can turn it off. There can be 50 links to one item.

## When a link stops

The server looks at each request whether the maker may still share the item. So nothing has to be cleaned up for a link to stop.

| What happens | The link |
|---|---|
| The item is renamed, or moved to where the maker may share too | Goes on |
| It goes in the trash, or a folder above it does | Rests. It works again when the item is put back |
| It is moved to where the maker may not share, or the maker can only view the space now | Rests |
| Pocket ID hasn't confirmed the maker for 90 days | Rests until they sign in |
| Pocket ID refuses the maker, as when they are disabled or leave the group | Rests at once, until Pocket ID confirms them again |
| Pocket ID says that the maker may not use Filgruvan any more | Ends |
| The maker is removed here | Ends |
| The item is deleted for good | Ends |
| Its day is over | Stops. The maker can give it another end for 30 days, then it is forgotten |
| It gets a [label](labels.md) such as CUI, or a folder above it does | Rests. It works again if the label goes |
| Public links are switched off | All stop. They go on when it is switched on |
| A backup is restored | All stop, as links that were turned off since would be back. An administrator looks at the list and switches them on. Each rests until its maker has signed in again |

What is put into a folder with a link is public from then on, unless it has a label. The folder says *Public link* above its contents.

New rules, such as a password for each link, hold for new links and for changes. What was there before stays as it is.

## What a visitor sees

- Name, kind, size and date of what is in the item **now**, and the contents. Folders can be browsed and downloaded as a zip, and packages come as a zip.
- Not: older versions, what is in the trash, timelines, search, names of folders above, names or addresses of people, symbolic links, anything with a [label](labels.md).
- Pictures, PDFs, text, sound and film show in the page. For everything else there is only a download.
- Someone who is signed in sees the same as everyone else.

## Security

| Concern | What is done |
|---|---|
| Guessing the address | It has 256 random bits |
| Someone reads the database or a backup | It only has the SHA-256 of the address, and passwords through PBKDF2 (HMAC-SHA-256, 600,000 rounds, a salt each). So **the address is shown once**, and a lost one has to be replaced |
| FIPS mode | PBKDF2 is the system's own: OpenSSL's module or Apple's. The server checks it with a known answer when it starts. Passwords have at least 8 characters, and OpenSSL's own checks for approved use stay on |
| Finding out which links exist | Unknown, ended, turned off and resting ones all give the same answer. The page at `/s/…` is the same for every address |
| Guessing the password | Ten tries for one link from one address in 15 minutes. Others can still open it |
| The password on its way | It is sent once. The browser gets a cookie that is only for this link, can't be read by scripts, and lasts 12 hours or until the password changes |
| Uploaded pages with scripts | Never shown, only downloaded. This holds for HTML and SVG. The kinds that are shown get a policy that lets nothing run |
| Mixing with someone's own session | The public part never looks at sessions, and the link's cookie opens nothing else |
| Search engines, and other sites learning the address | `noindex`, `no-referrer`, and nothing is stored in caches |
| Someone keeps the server busy | Visitors together get a part of it, see below |
| Traces | All of it is in the [audit log](audit.md) |

| Limit for visitors | |
|---|---|
| Requests from one address | 600 a minute. A whole folder counts as 30 |
| Passwords being checked | 2 at once |
| Looking things up | 4 at once |
| Downloads | 12 at once, 4 from one address. Each takes up to 24 MB of memory |
| Waiting for a turn | 10 seconds, then "try again in a moment" |
| A download that nobody takes | Ends after 5 minutes |
| A zip | 20,000 items |

A long download looks every 30 seconds whether the link still works.

The log has the first opening and the first download of each item from one address, and then once an hour how often it came again. Otherwise a film that is played in small parts would fill it.

## On Mac and iPhone

The Mac's *Share with…* window makes links to folders, with a password and an end, copies them, and turns them off. Labels, new addresses and other changes are on the web, and so are links to single files.

**Next steps**, not built:

1. *Public Link…* in Finder's menu for files. The window only opens for folders so far.
2. The same on iPhone and iPad. There is no sharing window there yet. The website works on a phone.

## For developers

| | |
|---|---|
| Code | [links.rs](../server/src/model/links.rs) for the rules, [api/links.rs](../server/src/api/links.rs) for the requests, [visitors.rs](../server/src/visitors.rs) for the limits, `links.js` and `public.js` for the web |
| Database | A new table, `links`, and `public_links` in `meta`. **The layout stays version 1**: the table is made if it isn't there, and nothing else changes. An older server ignores it |
| Settings | None in `filgruvan.toml`. An administrator sets them on the web |

## Limits

- Behind a reverse proxy, all visitors have the proxy's address. They then share the limits, also the one for passwords.
- Whoever has the link can pass it on, and keep what they downloaded.
- Someone at many addresses can use up what visitors get together. Links are then slow or busy; the rest goes on.
- A maker who is told of a new rule isn't asked to change older links. Administrators see which have no password or end.
- Pictures in a visitor's list have no small previews.

## What was tried, and what wasn't

Tried in a browser against a development server: switching on, making a link, a wrong and a right password, folders, previews, a page with HTML, the zip, an ended link, a new address, turning off as an administrator, and the list of activity. As a visitor and as an owner, also in a window the size of a phone.

The tests cover what is said above about visitors, passwords, limits, the log and when links stop, with both cryptographic modules. The Mac's part was tested against a server. Its window was only looked at in a picture with two links, not used by hand, and the form for a new link hasn't been seen.

Not tried: a server in FIPS mode, a real phone, other browsers, many visitors at once over the internet, and files of many gigabytes.

## Sharing with another Filgruvan server

This is a proposal. Nothing of it is built.

### What works today

The Mac app and the Linux client can be [signed in to several servers](install.md#connect-another-server-or-account). So if the other server's Pocket ID has an account for someone, they get a shared folder from there beside their own. It is a real share, to view or to edit, with their name in the log. The cost: an account and a passkey more for each person, and someone who has to make it.

### How others do it

| | |
|---|---|
| [Nextcloud](https://docs.nextcloud.com/server/stable/user_manual/en/files/federated_cloud_sharing.html) | You share with `name@server`. They accept, and the folder shows in their files. Or they open a public link and choose *Add to your Nextcloud* |
| [Open Cloud Mesh](https://datatracker.ietf.org/doc/draft-ietf-ocm-open-cloud-mesh/) | The protocol for that between Nextcloud, ownCloud, OpenCloud, Seafile and CERNBox. A draft at the IETF. It covers invitations, telling the other server of a share and of its end, and signed requests. The files themselves go over something else, such as WebDAV. It says nothing about conflicts, as far as was read: the first quarter of version 07 in full, the rest as a summary |

### Three ways

| | A. Follow a public link | B. A share between Filgruvan servers, with an invitation | C. Open Cloud Mesh |
|---|---|---|---|
| How | Someone gives their own server a link. It shows the folder among theirs | Ann invites `bob@files.example.org`. Bob accepts on his own server, and the folder shows beside his files | As B, by the common protocol and with WebDAV |
| Who it is | Nobody in particular | Bob's server vouches for him, as Pocket ID does for it. Ann's server knows servers, not people | As B |
| What they may do | View | View or edit | View or edit |
| Who holds the files | Ann's server. Bob's fetches them when asked | Ann's server. Bob's passes them on, and may keep a copy for speed | As B |
| Ending it | The link is turned off | Ann's server refuses at once and tells Bob's, which takes the folder off his devices. As with every share, what he copied elsewhere stays | As B, if the other server does its part |
| Two people save at once | Can't happen | Ann's server decides, as today: the second one becomes a file beside it | WebDAV has no such rule. Saves could be lost |
| Encryption | Each connection has TLS 1.3. Both servers can read the files | The same. A copy at Bob's is encrypted with his server's key | The other server may do as it likes |
| Audit | Ann's log has the address of Bob's server | Ann's log has `bob@files.example.org`, as his server says. Bob's has his devices | As B, with less detail |
| FIPS | Nothing new | Servers sign with P-256, which both modules have | Ed25519 is recommended. Whether each validated module may use it has to be checked |
| Works with | Filgruvan | Filgruvan | Nextcloud and others |
| Effort | Small: about a third of public links | Large: about three times public links. Half of that for viewing only | Larger than B, and WebDAV in both directions |

In all three, someone's devices only talk to their own server, and a public address is needed for each server that others share from.

### Recommendation

**B, first for viewing only.** Then a share is with a person, ends when it should, and is in both logs. It can later grow to editing with the rules for conflicts that are there already.

- Not A: what is a link for anyone becomes a permanent way in, without a name. Building it wouldn't help with B.
- Not C for now: it gains other products, but loses the care for conflicts. If B borrows its form of address and its invitation, C stays possible.
- An administrator should have to allow each other server by name, and the default should be none.
- **If it is only for a few people who could have an account at both servers, nothing needs to be built.**

Sources for the table of what others offer: Dropbox [permissions](https://help.dropbox.com/share/set-link-permissions), [end](https://help.dropbox.com/share/link-expiration), [teams](https://help.dropbox.com/teams-admins/admin/team-links), [viewers](https://help.dropbox.com/share/viewer-information), [file requests](https://help.dropbox.com/share/received-file-request) · Google [downloads](https://knowledge.workspace.google.com/admin/security/dlp-disable-download-print-copy), [not a boundary](https://bughunters.google.com/learn/invalid-reports/google-products/5300109711245312/download-print-copy-protection-bypasses-in-drive), [end for people](https://workspaceupdates.googleblog.com/2016/03/set-expiration-dates-for-access-to.html), password [according to Zapier](https://zapier.com/blog/password-protect-google-drive-folder) · Microsoft [settings](https://learn.microsoft.com/en-us/sharepoint/turn-external-sharing-on-or-off), [sharing](https://support.microsoft.com/en-us/office/share-files-and-folders-in-microsoft-onedrive-9fcc2f7d-de0c-4cec-93b0-a82024800c07), [downloads](https://support.microsoft.com/en-gb/office/block-downloads-for-view-only-files-in-sharepoint-and-onedrive-6051184b-62ac-4149-b874-13dcd40ef91e) · Box [links](https://support.box.com/hc/en-us/articles/360043697554), [who opened it](https://support.box.com/hc/en-us/articles/360043696594-Tracking-User-Access-Stats-on-Files) · Nextcloud [administrators](https://docs.nextcloud.com/server/latest/admin_manual/configuration_files/file_sharing_configuration.html), [people](https://docs.nextcloud.com/server/latest/user_manual/en/files/sharing.html)
