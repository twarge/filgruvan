# Concurrent saves and deletes

## When a commit reply is lost

[The model](../server/src/model.rs) records the content revision, size, data and resource-fork hashes, and modification time in the same transaction as the commit. Replaying the same upload ID or package key rechecks access. A rename can change the returned name and location. A later save cannot change which bytes the reply acknowledges.

If the current content revision differs, the reply carries the original revision and sets `refresh`. [File Provider](../mac/Sources/Files/FilesExtension.swift) requests the current bytes on create, recovery and modification. A further edit based on the acknowledged revision still conflicts with the later save. The Mac also refreshes files and packages when a metadata-only operation returns newer contents.

The server retains receipts for two days. They do not keep old versions alive. If the original item or the conflict copy has disappeared or become inaccessible, replay fails instead of acknowledging a different file. An old receipt missing its content record returns `changed`. Retrying with a fresh upload key starts another operation, so the client must retain its original write base.

## Trash and immediate deletion

A Finder delete of a live item puts it in the web Trash, including a newly created file or an empty folder. This can increase storage use until Trash expires or is emptied. The Mac offers undo after it counts at least 500 files. A user can also recover them on the web without that alert.

If an ancestor is already in Trash, deleting its child from a stale listing leaves the child recoverable with the folder. Finder can purge a Trash entry only if the target itself was trashed and the supplied metadata revision matches that entry. Other users' entries and files sent directly to web Trash remain protected. An explicit permanent deletion on the web and the retention policy still remove data.

## Confirming the right change

The [web upload dialog](../server/web/files.js) sends the confirmed item's ID and both revisions with its parent and name. The server compares all of these again inside the commit transaction. If the occupant changes, the browser asks again. If the name becomes free, the browser tries a normal create, which still checks for a collision.

Trash and symbolic-link target changes through PATCH require the observed content revision (`base`) and metadata revision (`seen`). Finder uses the versions supplied with the edit. For a stale move to the Trash, Finder gets the item as it is on the server, which takes it out of the Trash again with the newer contents. The File Provider documentation names “deletion rejected” for deletions only, and says that other errors make the system retry a move. A conflicting link target stays unsynced with a visible error so the user can reconcile it.

Upgrade the Mac clients before switching the server and reload browser tabs after the switch. Pause conflicting writes until all clients are current. An older server ignores the new preconditions. An older client cannot perform unversioned trash or link changes on the new server. The server adds the receipt table when opening an existing database.

## Verification

Run from the repository root.

```sh
cargo test --manifest-path server/Cargo.toml --lib model::tests::
cargo test --manifest-path server/Cargo.toml --test server -- each_route_asks_who_may the_past_can_be_seen_and_brought_back
make test-app
make test-live
```

The model tests cover a stale child delete with retries, restore and retrash, receipt replay after rename, edit or deletion, subsequent conflicting edits, replacement after a name changes hands, competing link targets, and trash versus a new save. The mass-delete test checks counts at 499, 500 and 501 newly created files, undoes the individual deletes, then deletes and recovers their containing folder. The HTTP tests cover required revisions and access checks. The Mac tests cover receipt decoding and the driver’s responses to stale edits.

For a manual check, leave the browser's Replace dialog open, move the target on another device and create a different file under the same name. Choose Replace once. Confirm that the browser asks again and that the new file is unchanged. For a Finder check, interrupt the response after a successful save and have another Mac save different contents before the first retries. Verify the first Mac downloads the later contents or preserves both edits in separate files.
