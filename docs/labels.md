# Labels, such as CUI

A label shows that a file isn't for everyone, and keeps it out of public links. Administrators can keep it from agents too. The server keeps it, so everyone who can open the file sees the same one, in Finder and on the web.

## In use

- **Give something a label**: right-click it in Finder and choose *Label…*, or use the menu of a file or folder on the web. Whoever can change the item can do that.
- **A folder labels everything in it**, also what is added later. Something in it with another label keeps that.
- **What leaves the folder keeps the label.** So does a copy: one that Finder makes in Filer, a conflicted copy, and one restored from the history.
- **Take it away** in the same place. That is up to those who decide [with whom the item is shared](sharing.md#who-may-share), and to administrators. In a labelled folder it isn't possible: move the item out first. Taking it off a folder takes the same label off everything in it, also what had it before the folder did.
- **See all of them** under *Labelled files* on the web.

An administrator chooses the labels under *Labels*. `CUI` is there from the start, and there can be ten, of up to 20 characters. A label that is taken off that list stays on what has it. The page also lists what has a label, by name, and can take it off.

## How it shows

| Where | What |
|---|---|
| Finder | An oval on the icon for CUI, ITAR and Confidential, and the label's name beside the item. Any other label shows as its name only |
| Web | An oval beside the name |
| iPhone, iPad and Linux | Not shown yet. It counts there all the same |

Finder shows one sign on an icon, so on a labelled item that is kept downloaded, the oval takes the place of the pin.

## What it does

- **Public links** don't show what has a label. A link to it can't be made. One that was there rests, and works again if the label goes. In a folder with a link, what has a label isn't listed, can't be opened, and is missing from the zip.
- **[Agents](agents.md#labelled-files)** such as Claude can read what has a label, unless an administrator bars that label under *Agents*. None is barred at first.
- **The [activity](audit.md)** says who gave, changed or took away a label (`label`), and has the label with every later entry about the item, such as a download.
- It doesn't change who can open something, or stop anyone from sharing the folder with people who have an account.

## Limits

- **It doesn't mark the document itself.** For CUI, [32 CFR 2002.20](https://www.ecfr.gov/current/title-32/subtitle-B/chapter-XX/part-2002/subpart-B/section-2002.20) asks for a banner marking in the document. Filer never changes what is in a file.
- **It stays behind when a file leaves Filer** by email, a USB stick or a download from the web. A copy that Finder makes carries it in the extended attribute `com.twarge.filgruvan.label`, which only Filer reads.
- **The Linux client doesn't know labels yet.** A copy made there, or a change that goes to *Recovered*, has the label of its folder only.
- **It is no proof of compliance.** Whether a server may hold CUI at all depends on much more, see [encryption](encryption.md) for that part of it.
- After an older backup is restored, labels are as they were then. Public links are off after that in any case.

## Inside

The label is noted with each item (`nodes.label`), not looked up from the folders above. So moving something out needs no special case, a Mac hears of a new label like of a new name, and a public link needs to look at one item only. The rule that whatever is in a labelled folder has a label is kept in `server/src/model/labels.rs`, where things are made and moved.
