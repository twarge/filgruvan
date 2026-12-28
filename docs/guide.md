# Filgruvan handbook

Filgruvan gives a person the same files in Finder, the Files app and a browser. **Filer** is the name shown on Apple devices. **My Files** is your personal space. Shared folders and team spaces can appear alongside it.

| I want to… | Start here |
|---|---|
| Connect to an existing server | [First sign-in](#first-sign-in) |
| Work offline, share or recover a file | [Everyday use](#everyday-use) |
| Install or maintain the service | [Operations guide](operations.md) |
| Understand how a save reaches another Mac | [Inside sync](#inside-sync) |
| Evaluate reliability | [Correctness review and regression cases](correctness-review.md) |

This handbook includes the fixes from the [sync review](correctness-review.md). Keep independent backups of important work. Deletions and changes propagate to other devices.

## First sign-in

Ask the administrator for the Filgruvan web address and membership in the sign-in group. Use the files address, for example `https://files.example.com`. Pocket ID has a different address and handles the passkey prompt.

1. Open the files address in a browser. It goes straight to Pocket ID; sign in there and you return to Filgruvan. After signing out, a page of Filgruvan’s own waits until you choose **Sign in with Pocket ID**. If you can sign in to Pocket ID but cannot open Filgruvan, ask the administrator to check group membership.
2. In **My Files**, choose **New folder**, name it **Sync check**, then **Upload** a disposable text file. Open it in the browser. This checks the account and server before adding a device.
3. Connect your device below. Open the same file, add a line, save and close it. Wait for transfers to finish, then reload the browser and open the file again. Confirm the line appears.
4. Rename the file in the browser and confirm the name changes on the device. This tests the return path. If either direction fails, keep the original and use [Troubleshooting](#troubleshooting).

### Mac

Use macOS 15 or later. If you received a built app, put **Filgruvan.app** in Applications and keep that filename. To build from source, install Xcode 27 or later and run `make app` from the repository root. The last line gives the app path. The [project](../mac/project.yml) uses automatic signing with the project's development team. A separate build team needs matching signing identities, app identifiers and shared entitlements for the app and extensions.

Open Filer, enter the files address, complete sign-in and click **Enable** when Finder asks. Keep **Open at login** enabled. Look under Locations in Finder. The menu bar icon [shows how syncing is going](install.md#connect-another-server-or-account) and opens account settings and **Sync Status…**.

For another server use **Account… → Add Server…**. To use a different account on the same server, sign out of Pocket ID in the browser first. Servers that you use on your other devices are listed there already, by way of iCloud. Check the location name before moving files. An administrator chooses it, and a new one changes the drive’s local path, including paths in scripts. See [multiple accounts](install.md#connect-another-server-or-account). Each location has its own download choices, even when two accounts can see the same shared folder.

### iPhone and iPad

Use iOS or iPadOS 18 or later. For a source build with Xcode 27 or later, open [the Xcode project](../mac/Filgruvan.xcodeproj) and run the **Mobile** scheme on the device. Sign in, then open **Files → Browse → Filer** and choose **Turn On** if iOS asks. If Filer isn’t under **Locations**, tap **⋯ → Edit** there and turn it on. Open the test document. Use the website for sharing, history and deleted files. Mac download preferences do not pin files on iOS. Changes from other devices show up within seconds while a folder is open in Files, and otherwise when you come back to it.

### Linux

A service keeps full copies in `~/Filer`. Follow [Set up a Linux computer](install.md#set-up-a-linux-computer), then check with `filer status`. Sharing, history and deleted files are on the website. The [design notes](linux-client.md) say how it treats conflicts and what was tested.

### Browser only

No Apple device is needed. Navigate into a folder before choosing **Upload**. Use the item menu for downloads, links, moves and **Move to Trash**. A viewer will see fewer actions. If a file already exists, use a distinct name whenever another person could be editing or replacing it. If the destination changes while you decide, review it again before replacing anything. Use Finder for document packages.

## Everyday use

### Choose what stays offline

| Command | Result |
|---|---|
| Open a file or choose **Download Now** | Get a local copy that the system can reclaim later. |
| **Keep Downloaded** | Request ongoing local availability, including new descendants. The website calls this **Keep on my Macs**. |
| **Remove Download** | Evict a local copy. For a kept item this can also stop keeping it across participating Macs. Inside a kept folder it can create an exception. |
| **Move to Trash** | Remove the item from its normal location for everyone. Use Remove Download to free device space. |

By default, your Macs share these choices. To change only this Mac, turn off **Sync kept folders with my other Macs** in **Account…**, allow it to connect, then change the pins. Turning sync on again combines choices. A folder kept by either side can become kept on both. The server can disable sharing of preferences for everyone. See [download policy](keep-downloaded.md#a-choice-for-one-mac).

Before travel, check available disk space yourself, especially with large files. Filer budgets what a new choice still has to download. Future additions and disk usage by other apps can still fill the drive. Open Filer, wait for transfers, disconnect and open the actual files you need, including a newly added file and any package. Reconnect before leaving if any fail. A pin expresses a request, not proof of a complete copy.

### Share and collaborate

In Finder or on the web choose **Share with…** on a folder. Select a person or group, choose **Can view** for reading or **Can edit** for changes, then confirm the folder appears for the recipient. **Copy link** gives an address to someone who already has access. It grants no rights. End sharing from the same menu.

Names and contents are shared. A rename by an editor affects everyone. Check Finder's warning before moving something across a sharing boundary. A recipient can leave a share on the web. If access disappears during editing, check **My Files → Recovered** and preserve any unsent copy. The same happens with a change to something you can only view. A notice tells you. Someone who can only view doesn't see earlier versions or deleted files, unless the [server allows it](sharing.md#the-rest). For nested grants and ownership see [sharing rules](sharing.md).

For someone without an account, choose **Public links…** on the web, if your administrator allows it. Copy the address when it is made, as it can't be shown again, and send a password another way. Whatever you add to the folder later is public too. See [public links](public-links.md).

For something that isn't for everyone, choose **Label…** in Finder or on the web, such as `CUI`. It counts for everything in a folder, and public links never show it. Agents can read it unless your administrator bars that label. The document itself still needs its own marking. See [labels](labels.md).

### Let an agent read for you

Claude or another agent can search, read and download your files, if your administrator allows it. It can't change, share or delete anything. You sign in with Pocket ID as always, so there is no key or extra password.

**Before you start:** what an agent reads goes to the company that runs it. A file can also hold text that tries to give the agent orders. So pick only the folders it needs, leave out those that strangers can add to, and be careful with agents that can also send or publish things.

You need the files address with `/mcp` after it, for example `https://files.example.com/mcp`.

#### Claude on the web, computer or phone

Do this once in a browser. The connection then works in all of Claude's apps where you use the same account.

1. In Claude, open [Customize → Connectors](https://claude.ai/customize/connectors) and choose **Add**, then **Add custom connector**.
2. Enter the address with `/mcp` and choose **Continue**. Enter a name if there is none, such as *Filgruvan*. Leave the sign-in settings as Claude found them, with no client ID or secret, and choose **Add**.
3. Choose **Connect**, and sign in with Pocket ID.
4. Go on with [what it may read](#choose-what-it-may-read).
5. In a chat, choose **+**, then **Connectors**, and switch it on. Try *What is at the top of my Filgruvan files?*

On a Team or Enterprise plan, an Owner first adds the address for everyone, under **Organization settings → Connectors**. Each member then starts at step 3, from [their connectors](https://claude.ai/customize/connectors/yours). A Free plan allows one custom connector.

#### Claude Code

1. Add the server, with your own address. `--scope user` makes it available in all your projects, not only in the folder you are in.

   ```sh
   claude mcp add --transport http --scope user filgruvan https://files.example.com/mcp
   ```

2. Sign in. Your browser opens.

   ```sh
   claude mcp login filgruvan
   ```

3. Go on with [what it may read](#choose-what-it-may-read).
4. Check it. `filgruvan` should say *Connected*.

   ```sh
   claude mcp list
   ```

#### Choose what it may read

After Pocket ID, a Filgruvan page asks *Let Claude read your files?*

1. Check the name of the agent. Go on only if you started this yourself just now.
2. Choose **Only folders that I pick** and tick them, or **Everything I can see**. Open a folder in the list to pick one inside it.
3. Choose **Allow**. You are sent back to the agent.

To choose other folders later, disconnect the agent and connect it again.

#### If it doesn't connect

| What you see | What to do |
|---|---|
| *Agents are switched off on this server* | An administrator switches them on under **Agents** |
| *This agent isn't one that people can connect here* | An administrator adds it under **Agents**. See [how](agents.md#switching-them-on) |
| *Your Pocket ID account isn't in a group that may use Filgruvan* | An administrator adds you to the group |
| *This took too long, or was answered already* | Start again from the agent. The page waits for ten minutes |
| Claude can't reach the server, but your browser can | Claude's apps connect from Anthropic's cloud. An administrator checks that agents are on, and that the [firewall lets them in](agents.md#switching-them-on) on port 443 |
| A folder isn't in the list | Shared spaces are closed to agents until an administrator allows each. A label such as `CUI` can be kept from them too |
| It worked before, and now asks you to connect again | It wasn't used for 30 days, or someone ended it. Connect it again |

**To end it**, open the menu with your name on the web, then **Your devices**, and choose **Disconnect** beside the agent. Its access ends at once. Removing it only in the agent leaves it in that list until it has been unused for 30 days. [Agents](agents.md) has all that they can do and see.

### Resolve competing edits

When two different saves start from the same version, the first accepted save normally keeps the name. The server places the competing save beside it as a separate file. Other readers of the folder may see both.

1. Stop editing on all devices. Copy both versions outside Filer before resolving anything.
2. Open **Timeline of Changes…** to identify authors and times. Compare the contents. For a package, open each whole document in its own app.
3. Merge changes into one file, save it, then open the result from another device. Remove the extra copy only after checking the result. If the expected second file is absent after a retry, inspect retained versions and the originating Mac.

### Recover an earlier version or deletion

- **Wrong contents** — use the file's timeline. Preview or download the older version first. **Restore** creates a new current version. A timeline entry may outlive its bytes.
- **Missing file** — check the web Trash, especially for a shared folder or an immediate delete. Finder shows a narrower view. Check the original folder and the name after recovery.
- **Many changes** — choose **Browse History…** in Finder or the clock above the web folder. Step back, inspect the selection and restore only what you need. Newer additions stay. A move or rename creates a copy in the original folder under the earlier name, with a numbered suffix if necessary. The current copy remains in place.
- **Mass deletion** — stop the process doing the deleting. Preserve surviving copies separately. Use the Mac's undo offer if available, then verify the tree. The alert comes after deletion. Check the web Trash for immediate deletions, including new files and empty folders. Avoid emptying Trash during investigation.

### What to keep outside the drive

Keep active databases, Git repositories, virtual machines and live photo or video libraries elsewhere. Sync an exported or closed archive when appropriate. Some libraries, temporary files and names ending in `.nosync` are excluded. An app bundle or Xcode project can arrive file by file. Check [limitations](features.md#limitations) before adopting [Desktop and Documents](install.md#keep-desktop-and-documents-in-filgruvan), which is optional and affects both folders together. [Siri and Shortcuts](install.md#use-siri-and-shortcuts) can find and open files by name.

### Sign out or replace a device

Wait for pending work and confirm the newest files in a browser. Copy anything unsent outside the drive. Use **Sign Out…** for the intended account. Filer removes that location and tries to show a folder with unsent work. On iPhone check **On My iPhone → Filer**. Deliberate sign-out forgets local download choices. If the device is missing, end its session under **Signed-in devices** on the web. An offline device cannot receive that change until it reconnects.

## Troubleshooting

| Symptom | First checks |
|---|---|
| Finder location missing | Open Filer, check the account, enable the location in Finder and finish any outstanding sign-in. |
| Upload stuck | Open **Sync Status…**, read the error and retry after checking access, free space, server quota and excluded names. Preserve unsent work before signing out. |
| Changes appear only on the web | Leave the app running, reconnect, confirm the right account and open the affected folder. Check a second file to distinguish a single conflict from a connection issue. |
| File won't open offline | Reconnect, check parent exclusions and account download switches, then open the file fully and repeat the disconnected test. |
| Search misses a document | Search by filename, or try the folder directly. Only PDF, Word, `.odt`, `.rtf`, plain text and Markdown files are found by what they say, a moment after they arrive. **Overview** on the web says if the server can't read documents. |
| Multiple people cannot open files | Ask the operator to check storage, the service and sign-in. Report the time, account, operation, affected device and error text. |

## Inside sync

### From save to another device

1. Apple's File Provider presents a folder listing before downloading contents. An item has a stable ID, a content revision and a metadata revision. A rename therefore need not download unchanged bytes. The [extension](../mac/Sources/Files/FilesExtension.swift) translates Finder operations into server requests.
2. For a multipart upload the client creates an upload, sends numbered parts and can ask which parts arrived. The [file API](../server/src/api/files.rs) finishes the staged object and submits a commit with the intended destination or existing ID and base revision. Small uploads have a shorter path.
3. The [server model](../server/src/model.rs) checks the destination, permissions, quota and competing version. SQLite records the visible item, version references, sequence and commit receipt. Storage publication and the database commit are separate operations. A retry uses the saved revision. If a later save changed the contents, the client requests a fresh download.
4. The [Mac app](../mac/Sources/App/Sync.swift) listens on `/api/events`. A message prompts a refresh. The [change enumerator](../mac/Sources/Files/Enumerators.swift) reads `/api/changes?since=…`, reports updates and removals, and returns the cursor to File Provider as its next anchor. It requests more pages when indicated, even if a page contained only changes that are no longer visible. The anchor can also carry a receipt for local policy changes. The extension reoffers those changes until File Provider returns the receipt.
5. File Provider fetches bytes on demand or under the effective download policy. The app retries a lost event connection with delays up to a minute. After cursor expiry the extension requests a fresh comparison. Open folders can catch up before background work finishes.

### Why an item appears or disappears

A space is a storage and quota boundary. A sharing zone identifies a subtree with a particular set of grants. The same item can appear beneath a different visible root for each person. The cursor records a view stamp and sequence. Changes of view can require role updates, new roots or removals for a whole subtree. Deletion records let a client learn about items no longer in the live tree. A removal from one person's view can mean loss of access while the owner still has the file.

The nearest explicit keep choice on a path governs its descendants. A shared choice belongs to one person. Each Mac also tracks what it accepts locally. In independent mode the Mac sends choices for size calculations without storing that list on the server. See [server policy](../server/src/model/keeping.rs) and [local state](../mac/Sources/Shared/KeptHere.swift).

### Packages and history

When macOS supplies a package as one item, a [manifest](../server/src/model/package.rs) describes its folders, links and component objects. Unchanged components can be reused. A conflict creates a whole competing package. Individual writes made by an application over time can still produce intermediate saves. Ordinary folders have no equivalent transaction across their children.

[Folder history](../server/src/model/history.rs) reconstructs past placement and retained contents. [Timeline](../server/src/model/timeline.rs) describes events on an item, including changes whose old contents have expired. Both depend on the same database and object store as current files. See [recovery](operations.md#restore-a-server) for loss of that infrastructure.
