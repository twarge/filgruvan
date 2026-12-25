# What Filgruvan does, in detail

Each part, with its settings and its limits. [The handbook](guide.md) is the shorter way in.

## Sharing a folder

In Finder, right-click a folder in *My Files* and choose *Share with…*. On the
web, use the folder's menu. Type a name, email address or group, then choose
*Can view* or *Can edit*. You can share any folder, at the top level or
deeper, and end the share in the same place.

- **Everyone sees the same folder.** If someone who can edit renames it, the
  new name appears for all, and no files are sent again.
- **Only the owner's side moves, deletes or shares it.** Others can leave it
  on the web. In a shared space, everyone who can edit the space may share.
- **Who can only view** sees what is there now, not earlier versions or what
  was deleted. Set `viewers_see_past = true` in `filgruvan.toml` and restart
  the server to show those to viewers too.
- **When access ends**, the files disappear from that person's Mac. Changes
  that hadn't been sent yet go to *Recovered* in their *My Files*. So does what
  someone saves in a folder that they can only view.
- **Storage** counts towards the folder's owner.
- **In Finder**, a shared folder has two people on its icon, and beside its name
  whose it is. Finder asks first when a move changes who can see something.

The Mac says when someone shares a folder with you, a file stays unsynced, two
people saved the same file at once, a change of yours went to *Recovered*, the
server signed you out, or 500 or more files were deleted, with a button to put
them back. These notifications never name a file. Turn them off in the account
window.

People and Pocket ID groups can be chosen once someone has signed in.
Administrators can make more groups under *Groups*, and see or end every share
under *Shared folders*. They see who shares what, but not the contents.
To show *Filgruvan Users* instead of `filgruvan-users`, and to hear at once when
someone leaves a group, choose *Set up…* there and enter what it shows [in Pocket
ID](sharing.md#names-and-changes-from-pocket-id).
[How sharing works](sharing.md) has the details.

## Public links

For someone without an account, choose *Public links…* in the menu of a file or
folder on the web, or *New Public Link…* in the Mac's *Share with…* window for
folders. Whoever has the link can see and download what is there, now and
later, but not change it.

- **They are off at first.** An administrator switches them on under *Public
  links*, and can ask for a password or an end for each.
- **Copy the address at once.** Filgruvan doesn't keep it. If it gets lost,
  give the link a new one.
- **Turn it off** in the same place, or under *Your public links*. A link also
  stops when you may no longer share the item, or it goes in the Trash.

[How public links work](public-links.md) has the details, and what
visitors can't see.

## Labels, such as CUI

Right-click a file or folder in Finder and choose *Label…*, or do so in its
menu on the web. An oval on the icon and the name beside it show the label to
everyone who can see the item.

- **A folder labels everything in it**, and what is moved out keeps the label.
- **Public links never show** what has one.
- **Agents can read it**, unless an administrator bars that label under *Agents*.
- **Taking it away** is up to those who may share the item, and administrators.
  They also choose which labels there are.

[Labels](labels.md) has the rules, and what they don't do: the document itself
still needs its own marking.

## Agents

Claude and other agents can search, read and download files here for you, over
MCP. They can't change, share or delete anything.

- **They are off at first.** An administrator switches them on under *Agents*,
  and chooses which agents there are and which shared spaces they may read.
- **You pick the folders** when you connect one, or everything you can see. Add
  `https://<server>/mcp` in the agent, and sign in with Pocket ID.
- **What it reads leaves the server**, and goes to the company that runs the
  agent.
- **To end it**, open *Your devices*. It also ends after 30 days without use.

[The steps to connect one](guide.md#let-an-agent-read-for-you) are in the
handbook. [How agents work](agents.md) has the details, and what they can't see.

## Keeping folders downloaded

Right-click a folder or file in Finder and choose *Keep Downloaded*. It gets a
pin, and all Macs signed in as you download it with everything in it, now and
later. On the web, use *Keep on my Macs*. The choice is yours alone: people you
share a folder with don't see it.

*Remove Download* takes the files off this Mac. If the folder is kept, that
also ends the keeping on your other Macs. They leave the files in place until
they need the space. Used on something inside a kept folder, it makes an
exception for that.

- **Small disks.** Before accepting a new choice automatically, Filer looks at
  what is still to be downloaded and aims to leave at least 10% of the disk or
  20 GB free, whichever is larger. If it doesn’t fit, use the switches in the
  account window to decide what to keep on this Mac.
- **Time.** macOS decides when to download. It usually starts within a minute or
  two, but can wait longer on a busy Mac. Open the folder to get it at once.
- **Finder's *Download Now*** gets files for this Mac and keeps nothing.
- **A list for one Mac.** Turn off *Sync kept folders with my other Macs* in the
  account window, and the two commands are about this Mac only. It starts with
  what it keeps now, and nothing is removed. Turn it on again, and what either
  this Mac or the others keep is kept on all.
- **A list for each Mac on a server.** Set `sync_kept_folders = false` in
  `filgruvan.toml` and restart the server. The switch is then off for everyone,
  and the website has no *Keep on my Macs*.

Filgruvan has to be open for a choice made elsewhere to arrive. The server and
the Macs both need a version that can do this.
[How it works](keep-downloaded.md)

## Seeing who changed a file

In Finder, right-click a file or package and choose *Timeline of Changes…*.
On the web, choose *Timeline of changes* in the file's menu. It lists who
changed the contents and when, the newest first, and who added, renamed,
moved, deleted or restored the file. Saves by one person with less than ten
minutes between them share a line, for up to an hour.

You can open or restore any version that Filgruvan still keeps. The list itself
stays complete for as long as the file exists, also after old versions are
gone.

In a shared file's timeline, people don't see renames, moves and trips to the
Trash that happened where they can't see, as before it was shared. Set
`full_timelines = true` in `filgruvan.toml` and restart the server to show
them to everyone who sees the file.

The times are the server's. Where the file has a clearly different date of its
own, as after working offline, you see that too. For a package, the list
doesn't say which files inside changed.

## Going back in time

In Finder, right-click a file or folder and choose *Browse History…*. You can
also open it from the menu bar icon. On the web, click the clock above a folder.

Use the arrows to step through changes. Select one item to skip straight to
changes to that item. Double-click a file to preview that version.

Choose *Restore* to recover the selection. Restoring a folder includes its
contents and leaves newer additions in place.

| What changed | What *Restore* does |
| --- | --- |
| You edited a file | Saves the old contents as a new version |
| You deleted an item | Moves it out of the Trash |
| You renamed or moved an item | Creates a copy in its original location and leaves the current item in place |

By default, Filgruvan keeps 50 versions per file and holds items in the Trash
for 30 days. Deleting a file in Finder moves it to the Trash on every device.
Deleting an item from the Trash removes it permanently.

If you use `rm` or *Delete Immediately*, look in the Trash on the web.
This includes new files and empty folders. In a shared space, members can
see who deleted each item. The Mac can offer to undo 500 or more recoverable
deletions after they happen. Emptying the Trash still removes items permanently.

For changes made before the server supported folder history, you can recover
older file contents, but Filgruvan has no record of moves or renames.
History shares the NAS with your files, so keep a separate backup.

## Troubleshooting

| Problem | What to do |
| --- | --- |
| A file won't sync | Open *Sync Status…* from the menu bar icon to review pending transfers, inspect errors and retry. |
| The NAS is offline | Work with files already on your Mac. The server can't open or save files until the NAS reconnects. Sync resumes automatically. |
| You suspect file damage | Run `filgruvan verify` to decrypt and check every file. |
| The master key may have leaked | Stop the server, run `filgruvan rotate-key`, restart the server and back up the new key offline. |
| A Mac is missing | End its session under *Signed-in devices*. Within a minute of coming online, the Mac removes downloaded files and keeps unsent changes in a separate folder. |
| Someone leaves | Disable their account in Pocket ID. Back-channel logout, or [provisioning](sharing.md#names-and-changes-from-pocket-id), ends sessions soon when configured. Otherwise, sessions end within an hour. |

### Recover from a server disk failure

Follow the [server recovery procedure](operations.md#restore-a-server).
Preserve unsent changes before reconnecting devices. Recovery requires the
matching master key, database backup and stored file objects. Verify the
restored data before resuming sync.

## Limitations

Photos and Final Cut libraries, similar libraries and virtual machines stay
local because syncing a partial update could corrupt them. Office lock files
and names ending in `.nosync` also stay local.

**Keep databases and Git repositories outside Filgruvan.** Filgruvan can't
identify them and may sync only part of a transaction. macOS also sends apps
and Xcode projects file by file, so another Mac can see an incomplete update.
Browsers can't upload packages. The *locked* flag doesn't sync.

The iPhone and iPad app signs in and puts your files in the Files app, where
*Copy Link* works. Sharing, versions and finding deleted files are on the web
there. While the app is closed, no notifications come and changes from other
devices can take a while to show.

On Linux, there are no marks in the file manager, notifications or choice of folders
yet, and files aren't downloaded on demand. Sharing and history are on the web
there. Mac tags stay as they are on the server but can't be seen.

Search finds words in PDF, Word, `.odt`, `.rtf`, plain text and Markdown files. Scans,
spreadsheets, slides and code are found by name ([more](content-search.md)). On a server
that runs on a Mac, PDF, Word, `.odt` and `.rtf` files are too: only Linux has the locked-down
service that reads them.

Filgruvan runs one server at a time without failover. An office with many Macs can have
[a cache](office-cache.md), so that a large file comes through its internet line once.
When a media player fetches a file in pieces, [the activity list](audit.md)
records that once an hour.

The Mac that uploads a file makes the small picture of it. Images and PDFs of
up to 10 MB that came without one, such as from a browser, get theirs when Finder on
an editor's Mac first shows them. That Mac downloads the file for it, which the
activity list records.
