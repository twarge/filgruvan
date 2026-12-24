# Folders shared to view

What someone can do, and what they see, in a folder that was shared with them *to view*. Studied on 24 December 2026 at `df32400`. Then 1, 2, 3 and a part of 5 below were changed, and each says how. 4, 6 and 7 are as they were. How sharing works in general is in [Sharing folders](sharing.md).

Below, Ann shares a folder with Bob, who may only view it.

## In short

- **The server holds.** Bob can't change anything, by any route that was tried.
- **Bob's work isn't lost**, but he wasn't told where it went. *Changed*
- **Copies he makes on a Mac were locked**, though they are his own. *Changed*
- **He saw more than Ann may expect:** earlier versions, and files she deleted. *Changed*

## What works

| What | How it was checked |
|---|---|
| Every route that changes something refuses a viewer | Server tests, and calls to a development server |
| Roles add up: a folder inside can be shared to change | Server tests, web |
| The web says *View only*, and offers no New folder, Upload, Rename, Move or Trash | Web |
| The open page follows a change of role at once, if no dialog is open | Web |
| A viewed file is read-only on the Mac and on Linux | Tests |
| A changed file goes to *Recovered* in *My Files*, and Ann's version comes back | Tests, Mac and Linux |
| A file that Bob deletes or moves away comes back | Test, Linux. On the Mac by reading |
| Bob can download, copy, keep downloaded, and leave a share that has his name | Server and web |

## What doesn't, by how much it matters

### 1. Copies of viewed files stay locked

Bob copies a file from the shared folder to *My Files* to work on it. The copy is read-only, and the Mac stores that on the server as the file's own setting, so other Macs lock it too. What the Mac puts in *Recovered* can be locked in the same way, when it already knew that Bob may only view.

The Mac can't tell “read-only as Bob may only view it” from “read-only as its owner wants it” (`readOnly` in `FileItem.swift`). On Linux the copy is read-only too, but only on that computer.

**Recommended:** the Mac ignores read-only for files that are new to the server, and both clients always make what goes to *Recovered* writable. The cost: a file that someone made read-only before adding it becomes writable once. Files that are locked already need unlocking by hand.

**Built** as recommended.

### 2. Nobody says that a change went to *Recovered*

Bob saves, and a moment later his text is gone from the file. The Mac gives no notice, and Linux only writes it to its log, not to `filer status`. For conflicts there is a notice.

It is easiest to run into with documents that are folders inside, such as `.rtfd`: their contents stay writable on the Mac, so an app can save without any warning.

**Recommended:** a notice such as *You can only view “Handbook”. Your version of “Plan.txt” is in Recovered*, and the same in `filer status`. Make the insides of viewed packages read-only.

**Built**, with one difference. The Mac's notice names the shared folder but not the file, as no notice names a file: *You can only view “Handbook”. What you changed is in Recovered, in My Files. Click to see it.* Many at once give one notice. `filer status` names the file. The files in a viewed package are read-only, its folders aren't, or the Mac couldn't replace them. So an app that saves by replacing files can still do it, and then Bob gets the notice.

### 3. Viewers see the past and the trash

- Bob can open earlier versions, also from before the folder was shared. In the test he read a salary that Ann had replaced before sharing.
- The web *Trash* shows him what Ann deleted since she shared the folder, and he can download it. He can't put it back, and nothing says why.

The first is [by design](sharing.md). But *to view* can be taken to mean what is there now, and the dialog where Ann shares doesn't say otherwise.

| Choice | Effect |
|---|---|
| A. Viewers see only what is there now | Safest. They lose *Browse History* and earlier versions |
| B. No deleted files for viewers, earlier versions as now | The *Trash* gets clearer. The past also has deleted files, so it must leave them out |
| C. As now, and the dialog says so | Least work. Ann has to read it |

**Recommended: A**, as only those who may change a folder can put anything back.

**Built:** a setting for the whole server, `viewers_see_past`, which is off. Off is A. On is as it was. Who may change a folder inside a viewed one sees the past of that folder.

### 4. Little shows that a folder is view-only

- On the web, the tag shows only once the folder is open. The sidebar and the lists don't show it, nor that a folder inside may be changed.
- In Finder a viewed folder has the same badge as any shared one. *Share with…* is hidden from people who can't share, so nothing there says what Bob's role is or who shared it, and he can't leave.
- Nobody is told when their role changes.

**Recommended:** a *View only* badge in Finder and a sign in the web's sidebar. For those who can't share, a menu entry *About This Share…* that opens the window the app already has. A notice when a role changes.

### 5. Linux: new things in a viewed folder

- A new file stays where Bob put it, with the problem *It can’t be sent: you may only view this folder*. The Mac is written to move it to *Recovered*.
- A viewed file that is renamed comes back, and the renamed one stays beside it with the same problem.
- A new folder that was refused is tried again after a minute, then two, up to an hour. If Bob may change the folder meanwhile, it still waits, and says that he may only view it.
- Folders aren't read-only, so nothing stops him at first.

**Recommended:** try again at once when a role changes. Make viewed folders read-only. Leave new files where they are: Bob sees them, and `filer status` explains.

**Built:** viewed folders are read-only. So the first two can only happen if Bob made something there before his computer heard of the new role, or made the folder writable himself. A folder with something of his in it stays writable until he takes that out. The third is as it was.

### 6. The web lets people try what can't work

- *Move…* starts from places Bob may change, so it can't reach a folder he may change inside one he may only view.
- Something can be dragged from such a folder onto the viewed one above it in the path. It is then refused.
- A file dropped on a view-only page isn't handled. The browser may open it in place of the page.
- A page whose role changes while a dialog is open keeps its old buttons. `fix/sharing-lifecycle`, not merged, has a change for this.

**Recommended:** fix the first three together. They are small.

### 7. Smaller things

| What | Recommended |
|---|---|
| Bob deletes a file, then becomes a viewer. It stays in his Mac's Trash and can't be emptied from it | Hide it from his Trash. *It is hidden now, unless `viewers_see_past` is on* |
| Undoing deletions then counts one file, and restores none, without a reason | Say how many couldn't be restored |
| The history window says *You can view this space*, also for a folder | Say *this folder* |
| An upload is refused only after the whole file was sent. By the code, the apps start one only if they haven't heard of the new role yet | Leave it |
| A tag that Bob puts on a viewed file vanishes | Leave it, and say so in the guide |

## How others do it

From their help pages. A dash means that the pages read didn't say.

| | Dropbox | Google Drive | Box | Nextcloud |
|---|---|---|---|---|
| Viewers can download | Yes | Yes, the owner can turn it off | Yes. *Previewer* can't | Yes, for links |
| Viewers see who else has access | Yes | – | – | Only who may share on |
| A viewer's own change on their computer | Goes to a folder *(view only conflicts)*, the original comes back | – | – | Refused with an error, as people report |
| Viewers see earlier or deleted files | – | – | – | – |

Dropbox does what Filgruvan does, but puts the reason in the folder's name. Turning off downloads isn't recommended: files in Finder are downloads.

Pages: [Dropbox roles](https://help.dropbox.com/share/set-folder-permissions), [Dropbox view-only conflicts](https://help.dropbox.com/share/view-only-conflict), [Google Drive](https://support.google.com/drive/answer/2494822?hl=en), [Box](https://docs.box.com/en/box-fundamentals/for-users/collaborating/collaborating-by-inviting-others/understanding-collaborator-permission-levels), [Nextcloud](https://docs.nextcloud.com/server/latest/user_manual/en/files/sharing.html), [a Nextcloud report](https://help.nextcloud.com/t/how-to-set-up-read-only-and-sync-not-allowed-because-you-dont-have-permission-to-add-files-in-that-folder/122198).

## What was tried, and what wasn't

- **Server and web:** a development server with two people, and the server's own tests.
- **Mac:** six temporary tests that call the File Provider extension as macOS does. How Finder copies a read-only file was tried in Finder itself.
- **Linux client:** four temporary tests, run on a Mac.
- **After the changes:** new tests of the server, the Mac and Linux, and the web as a viewer in a browser.
- **Not tried:** a viewed folder in a real Finder, as someone has to click *Enable* for a test copy. So what Finder itself says when Bob saves, renames or drags something in isn't known, and what is said about its badges and menus comes from the code. The iPhone and a Linux desktop weren't tried either.
