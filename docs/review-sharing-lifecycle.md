# Review handoff for sharing changes

Review branch `fix/sharing-lifecycle` against `745132a`. Run `git diff 745132a...HEAD` from the branch. The original checkout was being used for Linux packaging, so these changes are in a separate worktree. No change to the database schema, client API endpoints or role rules is required.

## What to check

1. **Removing a parent while keeping a child on Linux.** Give Bob editor access to both Outer and Outer/Inner, sync, then revoke only Outer. Previously Bob got Inner at the top and another copy under My Files/Recovered/Outer. In `linux/src/sync.rs`, `remove_gone` now defers cleanup of a folder containing a live child, propagating that decision to its ancestors. The normal move pass relocates the child by ID before the next cleanup. Check both an unchanged tree and an edit to Inner/file alongside an unsent Outer/new. Only the latter new file belongs in recovery. A child that the person moved into the folder on this computer is not waited for, because neither side would then move it: it is recovered, or comes back, with the folder. See `a_retained_share_moves_out_before_its_parent_is_removed` and `what_was_moved_into_a_lost_folder_does_not_hold_it` in `linux/tests/sync.rs`.

2. **A role changes twice during pagination.** In `server/src/model.rs`, a saved view can mark zones whose items may have mixed permissions. The mark changes the saved stamp and is absent from ordinary views. An interrupted comparison restarts at zero, retaining the original roots for moves and deletions. A comparison from an older server has no marker. If interrupted, it conservatively refreshes all zones still visible from the original view. The cursor format remains unchanged. Review `a_role_reversal_between_pages_repairs_already_delivered_items` in `server/src/model/sharing.rs` alongside `gaining_and_losing_spaces_are_changes`. One-item pages exercise both directions and a simulated legacy cursor. The HTTP page size is 500.

3. **Selecting a previous recipient.** Search for Ann, wait for a match, change the query to Bob, then press Return before the answer. Neither client should send a grant. In `mac/Sources/App/Sharing.swift` a text change invalidates results immediately and submitting rechecks membership. In `server/web/share.js` each input clears the buttons and handlers check their query generation. The browser test also clicks a detached button and verifies that the fresh result can still be chosen. See `changingTheSearchImmediatelyInvalidatesTheSelection` in `mac/Tests/SharingTests.swift` and `server/tests/sharing.html`.

4. **Recovery into an existing share.** Share Recovered with someone else and put a file at Recovered 2. Both clients should choose a private Recovered 3. The Mac checks the creation or name-collision response in `FilesExtension.recovered`. Its live test passes a unique base name so it never shares an existing recovery folder. Linux checks server parent and sharing flags plus the recorded local identity, or creates a fresh server folder and records its ID before moving work there. If another device has just made a private one of that name, Linux uses that. Review `recovery_skips_shared_folders_and_files`, `recovery_uses_the_private_folder_of_another_device` and `recoverySkipsSharedFoldersAndFiles`. In `linux/src/leave.rs`, sign-out still works offline. A late write whose original folder has gone can stay at the root of the local files left behind.

5. **Web reconnects.** An event stream starts at a new cursor, so a missed event is never replayed. In `server/web/app.js`, both ready and changed refresh the spaces list. A later request supersedes an earlier response. The page redraw waits while the user is busy. The browser test gains a share while a dialog is open, then loses the share while browsing it and checks the return to Home without a changed event.

## Verification

Of the branch by itself. It was merged into `main` on 24 December 2026, and all tests ran again there.

| Run | Result |
|---|---|
| Server on macOS | 105 library and 32 integration tests passed. One existing search benchmark ignored |
| macOS app | 163 tests in 22 suites passed |
| Live File Provider tests | 69 tests in 8 suites passed |
| Linux ARM64 in Lima | 56 passed, including 24 sync, 6 crash, 3 sign-out and 4 service tests |
| Headless Chrome | Recipient selection, deferred refresh, reconnect and removal of the open share passed |

The Linux VM's disk fell below the server's 1 GiB reserve during the first runs. The server correctly refused uploads with HTTP 507. The successful full run used `TMPDIR=/dev/shm` for the test data on a separate 3.9 GiB tmpfs. The reserve and all test assertions stayed enabled. The macOS test logs contained service connection warnings, including Contacts, without test failures.

## Reproduction and remaining review

- From `server/`, run `cargo test --offline` with dependencies cached. The existing large search benchmark is ignored by default.
- From the repository root on macOS, run `make test-app` and `FILGRUVAN_PORT=28843 FILGRUVAN_SECOND_PORT=28853 make test-live`. The live suite runs the File Provider driver against two development servers. It does not exercise a mounted Finder domain.
- From `linux/` in a Linux checkout with the sibling server directory, run `TMPDIR=/dev/shm CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 cargo test --offline --no-fail-fast`. Keep more than 1 GiB free on the test storage volume after compilation. The test server refuses writes below that reserve.
- Run `make test-web` with Python 3 and Chrome or Chromium. Set `CHROME` to override the executable. The test uses a temporary profile and a loopback server with production JavaScript and deterministic fetch and EventSource responses. Real network reconnects, Safari and Firefox still merit manual checks.

Recovery checks privacy when selecting a destination. Like any ordinary folder, it can subsequently be shared or moved. These changes do not lock it against concurrent sharing during an upload. They do not delete duplicates produced by earlier Linux versions or undo grants already submitted. Check any historical copies for local edits before removing them.
