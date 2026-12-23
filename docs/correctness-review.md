# Sync correctness review

The findings below describe commit `f53ba01` **before the fixes**. The original line numbers refer to that commit. See the [handbook](guide.md) for current behavior and [operations](operations.md) for upgrades and recovery.

## Regression coverage

The original run passed 81 server library tests and reproduced three failures. The three reproductions are now part of the regular test suite. From the repository root run `make test-server` for the Rust model and HTTP tests, `make test-app` for the Mac tests and `make test-live` for the File Provider driver with two development servers. These tests do not exercise Finder itself.

After the fixes, `make test` passed 92 server library tests, 29 HTTP integration tests and 158 Mac tests. The separate live driver run passed 66 tests in seven suites against two development servers. The Mac and live suites overlap. The driver calls the extension directly. Physical NAS power loss, Finder interaction and a manual browser replacement race remain outside this run.

| Coverage | What changed |
|---|---|
| [Concurrent writes and deletes](review-writes.md) · 5 findings | Stale child deletion, commit replay, mass deletion, web replacement and stale Trash or link changes |
| [Storage and history](review-storage.md) · 3 findings | Multipart retries, renamed items and quota accounting for restored resource forks |
| [Mac offline folders](review-mac.md) · 4 findings | Account isolation, disk budgeting, interrupted local notifications and lost opt-outs |
| [Server change tracking and recovery](#server-change-tracking-and-recovery) · 3 findings | Pagination, independent pins and repeated restore |

### Server change tracking and recovery

| Regression | Corrected behavior | Tests |
|---|---|---|
| Filtered pin page | Invisible events consume a page slot and advance the cursor through the scanned prefix. The next visible change remains reachable. | [filtered_keep_page_must_not_skip_next_choice](../server/src/model/keeping.rs) |
| Merge after moving independently pinned folders | Preserve explicit nested pins even where an ancestor currently supplies the same policy. | [independent_pins_survive_nesting_and_rejoining](../server/src/model/keeping.rs) |
| Repeated restore | Restore assigns a new epoch and notes the sequence at which it began. Revisions up to there stay as they are. The server derives later ones from the epoch and the internal sequence, keeping the integer format exact in JavaScript. Compare revisions for equality only. History and change pagination keep their ordered database sequence. | [offline_write_from_another_restore_becomes_a_conflict](../server/src/model.rs), [a_restore_leaves_the_revisions_of_what_is_in_the_backup](../server/src/model.rs) and [a_backup_and_the_key_are_enough_to_start_again](../server/tests/server.rs) |

## Original reproductions

### 1. Critical · A stale delete can bypass Trash

Mac A trashes Reports. Mac B on the same account still sees Reports/notes and sends a normal immediate delete for notes using the last revisions it saw. Restoring Reports produced an empty folder in `stale_child_delete_should_be_recoverable`.

[delete](../server/src/model.rs#L1189) skips the ordinary recovery path when an ancestor is trashed. Its metadata check only applies when the target itself is trashed. The same user's ordinary Trash entry passes the remaining checks. A normal delete can therefore reach delete_tree. Treat deletes under an unseen trashed ancestor as already satisfied. Require explicit purge intent tied to the observed Trash entry and its generation. Test a retry, another user, nested Trash entries and restore followed by a second trash.

### 2. Critical · Replaying a commit returns the wrong revision

A saved revision 6, lost the response, and B saved revision 7. Replaying A's key returned **7** in `replay_should_identify_committed_revision`. The [receipt](../server/src/model.rs#L1519) stores item IDs. [answered](../server/src/model.rs#L1427) reads today's items. The [extension](../mac/Sources/Files/FilesExtension.swift#L413) requests a fetch only for a conflict copy. A can consequently hold bytes from 6 tagged as 7. A further edit based on 7 can replace B's work without a conflict.

Persist the committed revision and result, recheck visibility, and require a refresh when the live revision differs. Test lost responses followed by rename, delete, another edit and conflict-copy removal. Require the next edit on A to preserve B's bytes.

### 3. High · Filtering a change page can skip a later pin

Pin A, B and C. Another user trashes A and B before the first Mac reads changes. With a page size of one, `filtered_keep_page_must_not_skip_next_choice` returned no updates for C across **all** pages. [keeping::changed](../server/src/model/keeping.rs#L20) reads limit plus one before [changes](../server/src/model.rs#L689) filters inaccessible items. With no surviving overflow event the cursor jumps to the head. The [HTTP limit](../server/src/api/files.rs#L259) is 500, so 501 filtered rows followed by a visible one exercise the same boundary. A separate full policy refresh might mask the omission.

Filter before limiting, or track how far each input was scanned and advance only through a complete prefix. Compare concatenated pages against a fresh listing for limits 1, 2 and 500, including a mixture of writes, pins and removals.

## Additional findings from source inspection

These are independent failure scenarios to test. Priority reflects the potential consequence. The linked lines refer to the reviewed revision.

| Priority | Trigger and consequence | Change and acceptance test |
|---|---|---|
| High | A multipart receipt survives an interrupted NAS write. [Part writers](../server/src/api/files.rs#L489) share a read lock and [write without flushing](../server/src/store.rs#L386). [Finish](../server/src/api/files.rs#L374) hashes receipts and [publication](../server/src/store.rs#L244) checks length and flushes. A missing middle block can survive both checks if the tail is present. | Serialize retries of the same part, make receipts durable with their bytes and validate staged contents before publication. Simulate a full-length file with a missing middle part and concurrent retries. Completion must fail or repair it. |
| High | [Restoring](../server/src/main.rs#L187) the same backup twice adds the same offset twice from identical starting values. Different first edits on the two branches can get identical [numeric revisions](../server/src/model.rs#L1678). The cursor epoch changes but the [client's write base](../mac/Sources/Files/FileItem.swift#L68) lacks it. | Include a generation or unique version ID in write preconditions. Replay an offline edit from branch one after the first edit on branch two. Require a conflict. |
| High | [Web Replace](../server/web/files.js#L498) asks about one item but sends parent and name. Move that item away and create another with that name during the prompt. The [server](../server/src/model.rs#L1481) can replace the new occupant, with no base check. | Bind confirmation to ID, location and revision in one transaction. Ask again on drift. |
| High | [Finder metadata changes](../mac/Sources/Files/FilesExtension.swift#L366) go through [PATCH](../server/src/model.rs#L1009) without DELETE's base check. A stale move to Trash can hide a later save. Concurrent link retargets can overwrite each other without recoverable link versions. | Check the observed revisions on destructive metadata changes. Test trash versus save and two different link targets from one base. |
| High | Immediately deleting 501 individual files created in the last ten minutes can bypass [Trash](../server/src/model.rs#L1276). The [Mac alert](../mac/Sources/App/Deletions.swift#L31) counts recoverable deletions after the fact. It cannot undo those purges. | Stage deletions before permanent removal. Test 499, 500 and 501 fresh and older items, both individually and under a folder. |
| High | [KeptHere](../mac/Sources/Shared/KeptHere.swift#L32) maps each node to one account location and reads choices by node alone. Two accounts on the same Mac can see the same shared ID. Pinning or clearing in one can affect the other. | Key by account location and item together, including reads in [FileItem](../mac/Sources/Files/FileItem.swift#L11). Test opposite choices and sign-out on two accounts sharing a folder. |
| High | The [space estimate](../mac/Sources/App/KeptFolders.swift#L16) multiplies bytes by the fraction of files missing. With 99 tiny files cached and one 100 GB file missing, it estimates about 1 GB. A 200 GB disk with 30 GB free passes. [Counting](../mac/Sources/App/KeptFolders.swift#L163) can also include cached exceptions. | Subtract only known eligible bytes at the right version. Budget conservatively for unknowns. Test uneven sizes, exclusions, simultaneous accounts and subsequent growth. |
| Medium | [Local changes](../mac/Sources/Files/Enumerators.swift#L96) are marked told before the observer receives them. Killing the extension in that window can lose a local pin change. | Track the local generation alongside the server cursor. Interrupt after each callback and require replay until the system presents the new anchor. |
| Medium | [Session pause](../mac/Sources/Shared/KeptHere.swift#L87) clears declines. A returning account can automatically accept previously declined downloads when [space permits](../mac/Sources/App/KeptFolders.swift#L187). | Keep declines through involuntary logout. Compare session expiry with deliberate sign-out. |
| Medium | [Merge](../server/src/model/keeping.rs#L128) can remove a child's independent pin even with empty input. Pin two siblings, move one inside the other, merge, then move it back out. | Preserve explicit choices if independent pins should follow moves. Specify this behavior and test the final move. |
| Medium | [History](../server/src/model/history.rs#L120) labels a same-folder rename as moved, but [restore](../server/src/model/history.rs#L231) only copies across parents. The old name can remain absent and older contents can be applied under the new name. | Compare name too. Test rename alone, rename plus edit, and reuse of the old name. |
| Medium | [Copying a historical file](../server/src/model/history.rs#L289) checks its main size while [quota usage](../server/src/model.rs#L1319) counts resource forks too. | Charge every referenced object for the new node. Restore a small file with a large fork near quota and require atomic rejection. |

## What other projects do

| Case | Evidence and implication for Filgruvan |
|---|---|
| Competing edits | [Seafile](https://help.seafile.com/syncing_client/file_conflicts/) keeps the first synchronized version and names the competing copy. [Nextcloud Desktop](https://docs.nextcloud.com/server/latest/user_manual/en/desktop/conflicts.html) downloads the remote version and keeps a local conflict file by default. Filgruvan creates a server-side sibling. Confirm that collaborators should see it and test that both versions survive retries. |
| Accidental deletes | [Seafile's FAQ](https://help.seafile.com/faq/) describes waiting for confirmation above 500 deletes by default. Filgruvan's alert comes after deletion. An undo feature requires recoverable items throughout the decision window. |
| Offline folders | [Nextcloud's File Provider change](https://github.com/nextcloud/desktop/pull/10063) addresses inheritance for new remote items. Add a file remotely after a folder is pinned, then disconnect and read it. Repeat inside an excluded subtree and after a move. A badge alone proves little. |
| Interrupted transfers | [Syncthing](https://docs.syncthing.net/users/syncing.html) checks incoming blocks against expected hashes and assembles a temporary file. Filgruvan also stages data. Test that the staged bytes still match the receipt after interruption. |

## Remaining integration checks

Run with two Macs, a browser, two accounts and a disposable store. Record item IDs, revisions, file contents, fork contents, paths and pending operations before and after reconnection.

- Race create/create with case and Unicode variants, rename/rename, opposite directory moves and a package save during download. Check for unique names, no cycles and a single complete package revision.
- Revoke a share during an offline edit, then grant it again under a different role. Check recovery of unsent work, nested shares, no stale writable entries and a complete fresh listing after cursor expiry.
- Interrupt uploads at each boundary between staging, receipt, publication and response. Restart both sides. Verify every acknowledged version opens and retries create no duplicates.
- Exercise quota exhaustion during package and folder restore, failed backup writes, unavailable storage, and a restore older than the purge window. Check both current files and retained versions against independent copies.
- Repeat policy changes while offline, with two accounts, after an extension restart and with the server switch disabled. Compare actual disconnected reads with the promised choices.

The earlier [edge-case study](edge-cases.md) records useful Finder observations. Its original gap list describes an older build.
