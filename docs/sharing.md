# Sharing folders

How sharing works, and why. The choices marked **[choice]** are the user's to confirm; what is built follows the recommendation.

## In short

- Anyone can share a folder of their own with people and groups, to view, or to view and change. It covers everything in it.
- For the others, it shows beside *My Files*, in Finder and on the web.
- A share belongs to the folder itself, not to its name or place. Renaming or moving it keeps the share, and sends no file again.
- Administrators see who shares what, can end any share, and manage people and groups. Sharing doesn't let them see files.

## Words

| Word | Meaning |
|---|---|
| Space | *My Files* of one person, or a shared space that an administrator made |
| Grant | One row: this folder, this person or group, this role, since when, by whom |
| Shared folder | A folder with at least one grant |
| Zone | All that has the same access: a space or a shared folder, without the shared folders further down |

## The model

Until now every item knew its space, and access was a list of the spaces someone may see. Now every item also knows its **zone**: the nearest shared folder at or above it, else its space. Access is a list of zones. So there still is one place that decides, `Access`, and one condition in each query.

- `nodes.zone` decides who sees an item. `nodes.space` stays where it lives, and whose storage limit it counts for.
- `grants` replaces `members`, for spaces and folders alike.
- Sharing a folder gives what is in it a new zone. Ending its last grant gives it back that of the folder above. That touches each item in the database once, and no file.

**Several ways in add up.** Someone's role in a zone is the best of all grants to them and their groups, on the folder or on any above it. A share further down can add to that but not take away: whoever may see a folder sees all in it.

**What was in the trash before a folder was shared** isn't shown to anyone new. It keeps the zone it had until someone puts it back. When the folder it was in then goes to other people, or is deleted for good, it stays behind in the nearest folder above that has its zone. So nobody gets to see it by moving things around.

This is per folder, not per person: whoever is added to a folder that is shared already also sees what was thrown away in it since it was first shared. The same goes for a shared folder inside one that gets shared later.

## Where a shared folder shows

At the top, beside *My Files* and the shared spaces. Someone who can see the folder it is in finds it only there, in its true place.

If the top already has something of that name, the shared folder shows as *Plans (Ann Berg)*, with the name of the person or shared space it comes from. This is only how it is shown to that person. Spaces go first, then what was shared first.

The path of an item ends, for each person, at the topmost folder they may see. Nothing above it is named, in no answer.

## Renaming

The folder has one name, for everyone. **[choice]** Whoever may change what is in a shared folder may also rename the folder itself. Whoever may only view it can't.

| What happens | Result |
|---|---|
| The owner or someone else renames the shared folder, or something in it | Everyone sees the new name. Same item, same share, nothing is sent again |
| Two people rename it at once, or one was offline | The last one to reach the server counts |
| Someone changes a file in it at the same time | Both hold: a change of name and one of contents don't get in each other's way |
| The new name is taken where the owner keeps it, and the one who renames can't see that | It becomes *Budget 2*. The other item isn't shown to them |
| The new name is taken where they can see it | Refused, as with any folder |
| The new name is taken at the top, for someone it is shared with | They see *Budget (Ann Berg)* |

## Finder asks before a move changes who can see something

| What someone does in Finder | Finder says |
|---|---|
| Moves something to where other people see it | Who can see the place will see it too |
| Moves something from there to where only they see it | The others will no longer have it |
| Moves something out of Filgruvan | The same, for everyone |
| Puts a shared folder in the Trash | It goes away for everyone |

Each has a box to stop asking, and the account window can bring them back. Copies don't ask. Finder compares zones, which the server now sends with each item. A Mac learns the zone of what it already knew when that next changes, and doesn't ask before.

## Moving and deleting

| What | Who may | What happens |
|---|---|---|
| Move something into a shared folder | Who may change both places | The people of the share see it. It counts for the owner of the folder |
| Move something out | The same | It is gone for whoever can't see the new place |
| Move it from one share to another | The same | Both of the above |
| Move the shared folder itself, also into another space | Who may change the folder it is in | The share goes with it. In another space, it counts for that space |
| Move a folder that is shared, or has a shared one in it, into or out of someone else's shared folder | Only who may share in both places | Refused for others, or they could bring in people the owner didn't choose, or take over the owner's shares |
| Put something in the trash | Who may change it | As in shared spaces: gone for all, and on the web everyone sees who did it. Only that person can delete it for good; after 30 days it goes by itself |
| Put the shared folder itself in the trash, or a folder above it | Who may change the folder it is in | It vanishes for the others. Put back, it returns to them with its shares |
| Delete the shared folder for good | The same | The shares end with it |

Someone who only has the share can't move or delete the shared folder itself. They can leave it, if it was shared with them by name.

When something is put back and its folder is gone, it goes to the shared folder it was in, so that putting it back doesn't end who sees it.

## Losing access

A share is ended, someone leaves a group, or is taken off the server. Then:

1. The server refuses them at once. There is nothing to wait for on the Mac.
2. Their Mac hears that everything in the folder is gone, the contents first, and removes it. If they can still see parts of it in another way, those stay.
3. **Changes that weren't sent yet are kept.** The Mac puts them in *Recovered* in *My Files* when it finds that their place is gone, or that they may no longer change it. A notice says so, and which shared folder it was. On Linux, `filer status` does. What is in *Recovered* can be changed, also if the original could only be viewed. Files that are new go there within a folder of the shared folder's name. This holds for any folder that is gone, shared or not.

On macOS and Linux, if *Recovered* is itself shared or is a file, look for *Recovered 2*, *Recovered 3* and so on. The client checks that the destination is a private folder in *My Files*. On Linux, a folder that stays shared independently moves out of its former parent before the client recovers any unsent work from that parent.

Someone who left a group in Pocket ID is noticed within the hour, as with shared spaces, or within minutes if Pocket ID [says so itself](#names-and-changes-from-pocket-id). Someone removed from Filgruvan altogether has no session, so their Mac removes nothing until it signs out; it can't get anything new.

When a person is removed, *My Files* goes, with all shares of folders in it.

## Who may share

Whoever may change things in the **space** the folder lives in: the owner of *My Files*, or those with change access to a shared space. Someone who only has a share can't pass it on, whatever their role. So the owner always knows who has access.

- Only folders can be shared. Not single files, not packages (a package is one document), and not *My Files* as a whole.
- They see everyone who has access, also through a folder above or the space.
- Someone who only has the share sees who it comes from, and their own access.
- To pick from, everyone signed in can look up the names, email addresses and groups of people on this server.

## People and groups

**[choice]** Groups come from Pocket ID, through sign-in, as before. Administrators can make extra ones in Filgruvan, and choose who is in them.

Pocket ID tells Filgruvan a person's groups at sign-in and every hour, as a list of names. So **a person or a Pocket ID group can be chosen only once someone has signed in**, and a group renamed there is a new group here.

An API key of Pocket ID stored here would give all people and groups at once, and isn't worth its risk. It belongs to an administrator of Pocket ID, and one that can write groups lets whoever steals it join any group, also the administrators' of every other app.

### Names and changes from Pocket ID

A sign-in only tells a group's short name, such as `filgruvan-users`. Pocket ID can also say by itself what it has, over SCIM. Filgruvan then shows *Filgruvan Users* wherever people read it, and hears within minutes when someone leaves a group or is disabled. This is off until an administrator sets it up:

1. In Filgruvan, on the web under *Groups*, choose *Set up…*. It shows an address and a token, once.
2. In Pocket ID, open the client for Filgruvan and enter both under *SCIM provisioning*. Leave *Sync groups* on.
3. Choose *Enable provisioning*, then *Sync now*. After that Pocket ID does it five minutes after a change, and every hour.

Pocket ID has to reach Filgruvan at its web address. It sends the names and email addresses of everyone who may use the client: all people in Pocket ID, unless the client is restricted to groups. Restrict it to those for Filgruvan, so that no others are kept here.

**A sign-in still decides who gets in and what they may do.** What comes over SCIM can take away, but never give:

| Pocket ID says | What happens |
|---|---|
| What a group is called | It shows. Shares hold on to the short name, so nobody gains or loses anything |
| Someone left a group | What they had through it is gone at once. If it was their last group for this server, their browsers are signed out |
| Someone joined a group | Their devices ask Pocket ID at once, and get what it gives. In a browser alone, it takes the next sign-in |
| Someone is disabled or gone | Their browsers are signed out, and their public links rest until they sign in again. Their devices ask Pocket ID, and are signed out if it says no |
| A group is gone | It has its short name again, and its members' devices ask. It may only be kept from this client now |
| Someone or a group that nobody here has | Kept, but it makes no account and can't be chosen when sharing |

So whoever steals the token can sign people out of their browsers, take groups away until the next sign-in or check, and call groups something else, but sees no files and gets nobody in. The token opens nothing else. Only its hash is kept.

**Which group is which.** Over SCIM Pocket ID sends the name for people, and at a sign-in the short one, but never both. It makes the short one from the other, so Filgruvan takes those for the same that have the same letters and digits: *Filgruvan Users* and `filgruvan-users`. If that isn't clear, an administrator chooses *Which group it is…* beside the group. Once known, it stays, also when the name for people changes.

## Administrators

- See all shares: folder, owner, with whom, role, since when, and end any of them.
- See people with their groups, set limits, remove people. Make, rename and delete Filgruvan's own groups, and choose who is in them.
- **[choice]** They see the names of shared folders, but can't open them. They could put themselves in a group that has access. The activity list then says so.

## The rest

| | |
|---|---|
| Storage limit | Counts for the space the folder lives in, whoever adds to it |
| History and versions | Whoever may change something sees its past too, also from before it was shared. What isn't in the share now is left out |
| The past, for viewers | **[choice]** They see what is there now: no earlier versions, no history, no timeline, and nothing that was deleted. With `viewers_see_past = true` in `filgruvan.toml` they see the same past as those who may change it. It counts for the whole server |
| What may only be viewed | Files and folders are read-only on the disk, so most programs are refused at once. The folders inside a package aren't. It is their own computer, so they can still change that, or save before it hears of a new role. Then it goes to *Recovered*. A copy belongs to who made it, and isn't read-only |
| Timeline of a file | All changes of its contents, and who made them, also from before it was shared. Renames, moves and trips to the Trash only if they happened in a place that this person can see now, and folders only by names they can see. Nothing says that something was left out. With `full_timelines = true` in `filgruvan.toml`, all of these show, with the file's old names, but still no names of folders they can't see |
| Search | Finds what is in shared folders, and the shared folders themselves |
| Conflict copies | Beside the original, with the name of who saved, as in shared spaces |
| Packages | One item, as everywhere |
| [Activity list](audit.md) | Sharing, changed roles, ended shares, leaving, groups and who is in them |

## What the sync clients hear

What someone sees can change without any item changing. The server keeps for each cursor what its holder could see, and tells the difference:

| Difference | What is sent |
|---|---|
| A new zone | Its shared folder, and if it was shared just now, also what is in it, without files. Otherwise the rest is listed when someone opens it |
| Another role in a zone, or another `viewers_see_past` | All of it once more, without files. Packages are fetched again after a change of role, as the files in them become read-only or writable |
| Only the shared folder's own place or shown name | Only that folder |
| A lost zone | All that was in it as deleted, the contents before their folders, except what is visible in another way |

A change of permissions can fill several pages. If sharing changes again partway through, the server repeats the affected zones with current permissions, even when someone has gone back to their original role.

The web app refreshes its list of places and the current page when the event stream reconnects. It waits for an open dialog, menu, selection or drag to finish before redrawing.

## Older versions of the app

A shared folder at the top is sent to Macs as a space, which every version knows. An older app shows it, and syncs it. It can't rename it and has no *Share with…*. When access ends, changed files that weren't sent stay on that Mac with an error, instead of going to *Recovered*. One from before `viewers_see_past` still offers the history to viewers, and then shows that the server refuses. What macOS does there with new files that weren't sent hasn't been tried.

The new app with an older server works as before. *Share with…* then says that the server needs to be updated.

## Limits

- Whoever renames a shared folder to a name that is taken where they can't see gets *Budget 2*, and so can tell that there is something called *Budget*.
- Someone who may change things in a shared space can share a folder there with themself by name, and so keeps it when they are taken off the space. It shows among the shares, with who did it.
- A group from Pocket ID is only its short name. If all leave it and another gets that name later, that one has its access.
- Sharing a very large folder keeps the server busy for a moment, as moving one between spaces does.
- No sharing with people who have never signed in, and no end dates. [Public links](public-links.md) have both, but only to view.
- Nobody is told by email that something was shared with them.
