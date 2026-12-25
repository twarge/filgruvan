# The audit log

The server records who did what to which item, from where and when, and gives it
to auditors through a read-only API. The same entries are in **Activity** on the
web. The code is in [audit.rs](../server/src/audit.rs) and
[api/audit.rs](../server/src/api/audit.rs).

- [Reading it](#reading-it): [keys](#keys-for-programs), [the call](#the-call), [following it](#following-it)
- [What is recorded](#what-is-recorded), [each way in](#each-way-in) and [what isn't](#what-isnt-recorded)
- [What can be relied on](#what-can-be-relied-on) and [what can't](#what-cant)
- [What comes from Box and Dropbox](#what-comes-from-box-and-dropbox)

## Reading it

Administrators can read the log. So can the members of one more group from Pocket
ID, if `filgruvan.toml` names it. They get no other rights by that:

```toml
[sign_in]
audit_group = "filgruvan-auditors"
```

They read it in a browser, after
[showing their passkey](operations.md#administration), and programs with a key.

Whoever reads the log sees the names and folders of everyone's items, also in
personal spaces. It never opens them, and has nothing of what is in them.

### Keys for programs

People sign in through Pocket ID, which a program can't do by itself. So someone
who may read the log makes a key for it: **Activity › Keys › New key**.

- A key reads the log. It opens nothing else, and can't make other keys.
- It lasts for up to a year.
- It stops working at once when it is deleted, and when whoever made it is removed
  or may not read the log any more.
- It rests while Pocket ID refuses them, for example because they are disabled there,
  or hasn't been heard about them for 90 days. The server learns of that at once if
  Pocket ID reports it, or when it next checks one of their devices. It works again
  once Pocket ID vouches for them. **Activity › Keys** shows which ones rest.
- Restoring a backup deletes all keys.
- It is shown once. The server only keeps its SHA-256.
- Making, deleting and using it is in the log too.

Send it as `Authorization: Bearer filgruvan-audit-…`. Never put it in an address.

### The call

```bash
curl -H "Authorization: Bearer $KEY" "https://files.example.com/api/audit/events?limit=500"
```

| Parameter | |
|---|---|
| `cursor` | Go on from where an earlier answer ended. `now` gives a cursor for all that comes from now on, and no entries |
| `limit` | 1 to 1000, or 200 if it isn't given |
| `since`, `until` | From this time on, and before that one: `2026-12-31T00:00:00Z`, or milliseconds since 1970 |
| `user` | The id of someone who did it or had it done to them. Also of a group or a key |
| `item` | The id of a file, folder, link or space |
| `type` | One or more [types](#what-is-recorded), with commas between them |
| `category` | All types of a category, instead of `type` |
| `result` | `done`, `refused` or `failed` |
| `newest_first` | `true` to go back in time |

An entry has to match all of them. What the server doesn't know, such as a misspelt
type, is an error: otherwise an auditor would take what comes back for all there is.

```json
{
  "events": [{
    "id": "5f0c2a91-1042",
    "at": 1798675200000,
    "type": "change_role",
    "category": "sharing",
    "result": "done",
    "reason": null,
    "actor": { "kind": "user", "id": "…", "name": "Bob" },
    "from": { "address": "192.0.2.7", "via": "device", "client": "Bob’s Mac", "session": "…", "request": "…" },
    "item": { "id": "…", "kind": "folder", "name": "Plans", "path": "My Files/Plans",
              "space": { "id": "…", "name": "Bob", "owner": "…" } },
    "participants": [{ "kind": "user", "id": "…", "name": "Cat" }],
    "details": { "role": "editor", "was": "viewer" },
    "summary": "Plans: Cat (editor)"
  }],
  "cursor": "5f0c2a91-1042",
  "more": true
}
```

| Field | |
|---|---|
| `id` | Never given to another entry, also not after a backup was restored |
| `actor` | `user`, `program` with a key or Pocket ID over SCIM, `server` by itself or on a command at its machine, or `unknown` for someone who isn't signed in |
| `from` | `via` is `web`, `device`, `agent` for [an agent](agents.md) that reads for them, `key`, `scim`, `command`, or `link` for someone with a [public link](public-links.md). `session` is the one in the list of devices and opens nothing. `request` is the same for all that one request did |
| `item` | As it was called and where it was right after the change. For deletions, right before. `label` is only there if it has [one](labels.md), such as `CUI` |
| `participants` | Those it was done to: `user`, `group` for one from Pocket ID, `local` for one made here |
| `details` | Depends on the type. `was` is what it was before |
| `summary` | For people to read. Programs shouldn't take it apart |

Entries from before the server had this API have fewer of these: no item, device
or details. New types and fields may be added. Ignore those you don't know.

`GET /api/audit/types` lists all types. People who may read the log manage keys at
`/api/audit/keys`, but keys can't.

### Following it

1. Ask without a cursor for all there is, or with `cursor=now` for what is to come.
2. Store what came together with `cursor`. It is there even if there are no entries.
3. If `more` is true, ask again at once with that cursor. Otherwise ask later.

A page can be empty while `more` is true: the server looks at up to 20,000 entries
at a time. After an interruption, go on from the last stored cursor, and drop
entries whose `id` you have.

With status 410 and the code `cursor_expired`, entries after the cursor are gone
because they were too old, or the cursor is from another server. Ask with `since`
instead, from the time of the last entry you have, and note that some may be missing.

| Status | |
|---|---|
| 400 | A parameter is wrong |
| 401 | No sign-in or key, or it doesn't work any more |
| 403 | Signed in, but not as someone who may read the log, or without a passkey in the last ten minutes |
| 410 | The cursor can't be used any more |

## What is recorded

| Type | Category | When | Details |
|---|---|---|---|
| `sign_in` | `sign_ins` | Someone signed in, with a browser or a device | |
| `open_administration` | `sign_ins` | An administrator or auditor showed their passkey and may administer for ten minutes, or do the one thing it `confirms` | `until`, `confirms` |
| `connect_agent` | `sign_ins` | Someone let [an agent](agents.md) read for them | `agent`, `folders` if they picked some |
| `sign_out` | `sign_ins` | Someone signed out | `session`, `client`, `via` |
| `sign_in_refused` | `sign_ins` | Pocket ID knows them, but they are in no group that may use the server | `who` |
| `sign_in_failed` | `sign_ins` | A sign-in didn't come to its end. The reason says how far it got. For an agent also `unknown_token` and `code_of_another_agent` | |
| `end_session` | `sign_ins` | Someone signed out a device, browser or agent from the list, or an administrator removed its owner, or took the agent off their list (`agent_removed`) | `session`, `client`, `via` |
| `session_ended` | `sign_ins` | The server ended it: `expired`, `signed_out_of_provider`, `refused_by_provider`, `not_in_group`, `provider_answered_for_someone_else`, or `token_used_twice` for an agent | `session`, `client`, `via` |
| `access_refused` | `access` | A request without a valid sign-in (`no_credential`, `not_signed_in`), for something the person may not do, or not without showing their passkey first (`forbidden`), or not see (`not_visible`), or a forged sign-out from the provider (`bad_logout_token`) | `asked` |
| `upload` | `files` | A new file or package | `version`, `size` |
| `save` | `files` | New contents | `version`, `size` |
| `conflict_copy` | `files` | Contents saved beside a file that someone else had changed | `of`, `version`, `size` |
| `copy` | `files` | A copy from the past of a file that is elsewhere now | `of`, `version`, `size` |
| `create_folder` | `files` | A new folder | |
| `create_link` | `files` | A new symbolic link | |
| `change_link` | `files` | A link points somewhere else | `was`, `target` |
| `rename` | `files` | Another name | `was`, `name` |
| `move` | `files` | Another folder | `was_in`, `now_in`, `path_was`, and `other_access` if other people can see it there |
| `change_details` | `files` | Dates, tags or whether it is a program | `changed` |
| `label` | `files` | A [label](labels.md) such as CUI was put on it and all in it, changed, or taken away. The `reason` is `moved` if it got it by going into a labelled folder | `was`, `label`, `items` (how many have it now, or lost it) |
| `add_picture` | `files` | A small picture for a file that had none | |
| `download` | `files` | Someone was given the contents, or an agent the text of it, with `part` as `text`, or all of it by a link that works once, with `part` as `whole file` | `size`, `version`, `part`, `through` |
| `preview` | `files` | The same, to show in the browser | `size`, `version`, `part` |
| `agent_search` | `files` | An agent searched | `found` (how many), `shown` (the files it was shown a line of), and `words` if administrators want them |
| `trash` | `files` | Into the trash | `items`, `at_once` if a device said to delete it |
| `restore` | `files` | Out of the trash | |
| `delete` | `files` | Deleted for good, by someone or because of `trash_days` | `items` |
| `empty_trash` | `files` | Someone emptied their trash. Each item has an entry too | `items` |
| `undo_deletions` | `files` | Someone took back many deletions. Each item has an entry too | `items` |
| `restore_version` | `files` | An old version is the current one again | `saved_at`, `version`, `size` |
| `restore_past` | `files` | Items came back from a folder's history. Each change has an entry too | `at`, `items`, `restored`, `missing` |
| `keep` | `files` | Someone chose what their Macs keep downloaded | `keep`, `was` |
| `share` | `sharing` | Shared with a person or group | `role` |
| `change_role` | `sharing` | Another role | `role`, `was` |
| `unshare` | `sharing` | Not shared with them any more, also because they or the group were removed | |
| `share_space` | `sharing` | An administrator set who is in a shared space. Each change has an entry too | `was`, `now` |
| `create_public_link` | `sharing` | Someone made a [public link](public-links.md) | `link`, `label`, `password` (whether it has one), `expires` |
| `change_public_link` | `sharing` | Its maker changed it. An `address` that is `new` means the old one stopped working | `link`, and what changed |
| `end_public_link` | `sharing` | It was turned off, or the server ended it. The `reason` then says why: `item_deleted`, `person_removed`, `not_in_group` or `expired` | `link`, `opens`, `downloads` |
| `open_public_link` | `sharing` | Someone who isn't signed in opened it | `link` |
| `public_link_refused` | `sharing` | It didn't open. The `reason` is `wrong_password`, `too_many_passwords`, `unknown_link`, `expired`, `in_trash`, `maker_may_not_share` or `switched_off` | `link`, if there is one |
| `add_user` | `people` | Someone signed in for the first time | `name`, `email`, `groups`, `is_admin` |
| `change_user` | `people` | Pocket ID says something else about them | What changed, each with `was` and `now` |
| `delete_user` | `people` | An administrator removed someone and their files | `email`, `groups`, `local_groups`, `is_admin`, `space`, `items` |
| `create_group` | `people` | A new group | `added`, `removed` |
| `change_group` | `people` | Another name or other members | `added`, `removed`, `was` |
| `delete_group` | `people` | A group was deleted | `members` |
| `push_person` | `people` | Pocket ID said [over SCIM](sharing.md#names-and-changes-from-pocket-id) that someone is new, changed, disabled or gone | `change` (`added`, `changed` or `removed`), `active`, `subject`, `user_name` |
| `push_group` | `people` | The same of a group. What its members lost at once has entries too: `change_user`, `session_ended` | `change`, `added`, `removed`, `was` |
| `name_group` | `people` | An administrator said which group of a sign-in one from SCIM is | |
| `set_up_scim` | `people` | An administrator made a token for Pocket ID | |
| `end_scim` | `people` | That token was turned off | |
| `create_space` | `spaces` | A new shared space | `quota` |
| `rename_space` | `spaces` | Another name | `was`, `name` |
| `set_quota` | `spaces` | Another storage limit | `was`, `quota` |
| `delete_space` | `spaces` | Deleted with all that was in it | `items` |
| `set_logo` | `server` | Another logo | |
| `remove_logo` | `server` | The logo was removed | |
| `name_drive` | `server` | An administrator chose what computers call the drive with these files | `was`, `name` |
| `add_cache` | `server` | An office has [a new cache](office-cache.md). By whoever got the link for it | `cache`, `address`, `offices` |
| `change_cache` | `server` | The cache has another address, certificate or office | `cache`, `address`, `offices` |
| `remove_cache` | `server` | It may not get files any more | `cache` |
| `set_labels` | `server` | An administrator chose which labels people can put on files | `was`, `now` |
| `set_public_links` | `server` | An administrator switched public links on or off, or set what they need | `was`, `now` |
| `set_agents` | `server` | An administrator switched [agents](agents.md) on or off, or set which there are and what they may read | `was`, `now` |
| `change_settings` | `server` | The server started with other settings than the last time | Each with `was` and `now` |
| `server_start` | `server` | The server started | `version`, `fips`, `settings` |
| `server_stop` | `server` | It was stopped. Without this before the next start, it crashed or lost power | |
| `back_up` | `server` | An administrator backed up the database, or a backup failed | |
| `restore_backup` | `server` | The database is from a backup from here on | |
| `rotate_key` | `server` | The master key was replaced | `objects`, `failed` |
| `erase` | `server` | Encrypted contents that nothing uses any more were removed from the storage | `objects` |
| `read_log` | `log` | Someone or a program read the log, once a day for each of them and their address, and again after a restart | |
| `create_key` | `log` | A key for a program | `key`, `expires` |
| `delete_key` | `log` | It was deleted | `key` |

### Each way in

A test compares this list with the server's routes, so that a new one can't be
forgotten. Any of them can also lead to `access_refused`.

| Route | Recorded as |
|---|---|
| `/auth/login`, `/auth/device` | What they lead to |
| `/auth/callback` | `sign_in` for a browser, `sign_in_refused`, `sign_in_failed`, `add_user`, `change_user`, `open_administration` |
| `/auth/admin` | What it leads to |
| `/auth/device/token` | `sign_in` for a device, `sign_in_failed` |
| `/auth/logout` | `sign_out` |
| `/auth/backchannel-logout` | `session_ended` |
| `/oauth/authorize`, `/oauth/consent`, `/oauth/consent/folders/{id}`, `/connect` | What they lead to |
| `/oauth/token` | `connect_agent`, `sign_in_failed`, `session_ended` if a token or code turns up twice. New tokens each hour aren't |
| `/mcp` | `download` once an hour for each agent and file, `agent_search`. Looking into folders isn't, nor that a link to a file was made |
| `/mcp/files/{token}` | `download` |
| `/.well-known/oauth-protected-resource`, `/.well-known/oauth-protected-resource/mcp`, `/.well-known/oauth-authorization-server`, `/.well-known/{*unknown}` | Not |
| `/api/sessions/{id}` | `end_session` |
| `/api/items/{id}` | Changes: `rename`, `move`, `trash`, `restore`, `delete`, `change_details`, `change_link`. Looking isn't |
| `/api/items/{id}/content`, `/api/items/{id}/blocks`, `/api/items/{id}/nearby`, `/api/items/{id}/manifest`, `/api/items/{id}/parts/{object}`, `/api/items/{id}/fork` | `download`, `preview` |
| `/api/nearby/tickets`, `/api/nearby/objects/{object}/parts/{part}` | Not. A cache asks for what `nearby` recorded, and gets it encrypted |
| `/api/items/{id}/picture` | `add_picture`. Looking isn't |
| `/api/items/{id}/versions/{version}/restore` | `restore_version` |
| `/api/items/{id}/label` | `label` |
| `/api/items/{id}/keep`, `/api/keeps` | `keep` |
| `/api/items/{id}/sharing` | `share`, `change_role`, `unshare`. Looking isn't |
| `/api/items/{id}/public-links`, `/api/public-links/{id}` | `create_public_link`, `change_public_link`, `end_public_link`. Looking isn't |
| `/api/public/{token}`, `/api/public/{token}/items/{id}` | `open_public_link`, once an hour for each address, or `public_link_refused` |
| `/api/public/{token}/password` | `public_link_refused`, if it is the wrong one |
| `/api/public/{token}/items/{id}/content`, `/api/public/{token}/items/{id}/zip` | `download` or `preview`, once an hour for each address and item, or `public_link_refused` |
| `/api/folders`, `/api/links` | `create_folder`, `create_link` |
| `/api/uploads/{id}/commit`, `/api/packages` | `upload`, `save`, `conflict_copy`, and `restore` or `trash` if it does that too |
| `/api/trash` | `empty_trash`, `delete`. Looking isn't |
| `/api/deletions` | `undo_deletions`, `restore`. Looking isn't |
| `/api/history/{id}/restore` | `restore_past`, and what it did |
| `/api/uploads`, `/api/uploads/small`, `/api/uploads/known`, `/api/uploads/{id}`, `/api/uploads/{id}/parts/{part}`, `/api/uploads/{id}/finish` | Not until they become a file |
| `/api/spaces`, `/api/items/{id}/children`, `/api/items/{id}/timeline`, `/api/items/{id}/versions`, `/api/history/{id}`, `/api/history/{id}/moments`, `/api/changes`, `/api/events`, `/api/people`, `/api/me`, `/api/sessions`, `/api/logo/{theme}`, `/api/public-links`, `/s/{token}` | Looking isn't |
| `/api/search`, `/api/search/text`, `/api/labelled` | Not |
| `/api/admin/backup` | `back_up` |
| `/api/admin/users/{id}` | `delete_user`, `end_session`, `unshare` |
| `/api/admin/spaces`, `/api/admin/spaces/{id}`, `/api/admin/spaces/{id}/members` | `create_space`, `rename_space`, `set_quota`, `delete_space`, `share_space`, `share`, `change_role`, `unshare` |
| `/api/admin/shares/{folder}` | `unshare` |
| `/api/admin/groups`, `/api/admin/groups/{id}` | `create_group`, `change_group`, `delete_group`, `unshare` |
| `/api/admin/scim`, `/api/admin/scim/groups/{id}` | `set_up_scim`, `end_scim`, `name_group` |
| `/scim/v2/Users`, `/scim/v2/Users/{id}` | `push_person`, `session_ended`. Looking isn't, nor saying the same again |
| `/scim/v2/Groups`, `/scim/v2/Groups/{id}` | `push_group`, `change_user`, `session_ended`. Looking isn't, nor saying the same again |
| `/scim/v2/{*unknown}` | Not |
| `/api/admin/logo/{theme}` | `set_logo`, `remove_logo` |
| `/api/admin/drive-name` | `name_drive` |
| `/api/admin/caches`, `/api/admin/caches/{id}`, `/api/caches/join` | `add_cache`, `remove_cache`. Making a link isn't |
| `/api/caches/here` | `change_cache`. That a cache is still there isn't |
| `/cache/{code}`, `/cache/{code}/program` | Not |
| `/api/admin/labels`, `/api/admin/labels/{id}` | `label`, `set_labels`. Looking isn't |
| `/api/admin/public-links`, `/api/admin/public-links/{id}`, `/api/admin/public-links/rules` | `end_public_link`, `set_public_links`. Looking isn't |
| `/api/admin/agents`, `/api/admin/agents/clients` | `set_agents`, `end_session`. Looking isn't |
| `/api/admin/overview`, `/api/admin/users`, `/api/admin/shares`, `/api/admin/sessions` | Looking isn't |
| `/api/audit/events`, `/api/audit/types` | `read_log` |
| `/api/audit/keys`, `/api/audit/keys/{id}` | `create_key`, `delete_key` |
| `/api/{*unknown}`, `/healthz` | Not |

The commands `restore` and `rotate-key` are recorded. `init`, `check` and `verify`
change nothing that is in the log.

### What isn't recorded

- What people search for, the folders they or their agents look into, and a device asking what is
  new. That would be most of the log, and tells little: contents are recorded when
  they are fetched.
- Small pictures. They show with every list of files.
- Uploads that never became a file, and old versions that go because of `versions`.
- Mistakes, such as a name that is taken, a conflict or a full space. Nothing
  happened, and nobody was refused anything.
- Something that isn't there at all. If it is there but hidden from the person, it
  is recorded, though they get the same answer.
- Successful automatic backups.

No entry has contents of files, tokens, cookies, keys, what people search for or whole
addresses. What agents search for is only there if an administrator chose so.
Names are in it: of people, devices, items and folders, and email addresses.

## What can be relied on

- **No change without its entry.** Both are written in the same database transaction:
  either both are there or neither. This is so for all changes to files, sharing,
  people, groups, spaces, sessions and keys. A download is recorded before its first
  byte is sent.
- **Nothing is skipped.** The server writes one transaction at a time and numbers
  entries in it. So they become visible in the order of their numbers, and none can
  turn up later before a cursor.
- **Entries stay as they are.** No call changes or deletes one, and the database
  refuses to change them. They go only when they are older than `audit_days`, a year
  by default.
- **They outlive what they are about.** They have the names of people and items from
  that time, and stay when those are deleted.
- **They are in the backups**, which are encrypted. The server makes one each hour in
  which anything was recorded.

An entry takes about half a kilobyte.

## What can't

- **Whoever controls the server's machine** can change the database, and the log with
  it. To have a copy that they can't change, have a program on another machine follow
  the log and store it there.
- **Restoring a backup** loses what was recorded since. `restore_backup` marks the
  place, and cursors go on after it: what comes then is new, also for a program that
  had read more than the backup has. Keys don't outlive it: programs need new ones.
- **A download that is recorded may not have arrived.** The connection can break.
- **Pieces of a file** that a player or a program fetches one by one are one entry an
  hour for each session, with `part`. If a Mac fetches only what changed in a file, `part`
  is `changes`.
- **Files from [a cache in an office](office-cache.md)** are recorded when the server gives
  out their key, before the first byte, with the cache's name as `through`. If the cache
  then fails and the server sends the file, there can be a second entry.
- **Refused requests and failed sign-ins** changed nothing, so they have a transaction
  of their own. If the database can't be written, the server's own log says so. The
  first is recorded at once. More of the same within an hour are counted, and follow
  as one entry with `again` and `since`. If the server crashes in that hour, the count
  is lost. After a thousand different ones in an hour, the others count together, so
  that nobody can flood the log.
- **Backups, the logo and commands** act on files outside the database. Their entries
  come right after.
- **Behind a reverse proxy** the address is the proxy's. The server doesn't trust
  what a header says about it. The proxy's own log has the addresses.
- **Copies on a device.** What happens to a file once a Mac has it is out of sight.

## What comes from Box and Dropbox

Both have a log for auditors with an API: Box's
[enterprise events](https://developer.box.com/guides/events/enterprise-events/for-enterprise/)
and Dropbox's [team log](https://github.com/dropbox/dropbox-api-spec/blob/main/team_log.stone).

| Taken over | From | Why |
|---|---|---|
| A cursor in every answer, also in an empty one, with a flag for more | Dropbox | A program needs no other state, and a short page isn't the end |
| `cursor=now` | Box | To begin with what is to come |
| Actor, origin, participants, details | Dropbox | Who did it, and to whom, are different questions. `user` finds both |
| An `id` for each entry | Box | Whoever reads a page twice can tell |
| Fixed types in categories | Dropbox | Programs filter by them. The names that Filgruvan had stayed |
| Its own right to read, without other rights | Both | An auditor needn't be an administrator |
| An error for a cursor that is too old | Dropbox | Better than a gap that nobody notices |
| Downloads and previews apart, failed sign-ins | Box | Auditors ask for them |

| Left out | Why |
|---|---|
| Two streams, one fast and one complete (Box) | Here one server writes, so the fast one is complete |
| Entries that come twice or out of order (both) | The same |
| Filters that are part of the cursor (Dropbox) | One can change them and go on |
| Registered applications with scopes and short-lived tokens (both) | Pocket ID would have to know each program. A key for this alone is simpler |
| Places on a map for addresses (Dropbox) | It would need data from someone else |
| Webhooks and held connections | Asking each minute is enough, and the server needn't reach anything |
