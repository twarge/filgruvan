# Mac offline folder correctness

These changes address the client findings in the [correctness review](correctness-review.md). The server still supplies one cursor for remote changes and computes folder totals. The Mac owns the following decisions.

## Account boundaries

[KeptHere](../mac/Sources/Shared/KeptHere.swift) stores each list separately for each Finder location. A shared folder can have the same item ID under two accounts. Listing, searching, opening and updating it all use the location that made the request. A Mac with independent choices ignores the server’s pins, including replies from requests started before the switch changed.

On first use, each list reads the old entries for that location. Once written, even an empty list takes precedence over the old format. This preserves the last owner recorded by older clients. An entry already overwritten by another account cannot be reconstructed.

Session expiry preserves local opt-outs, the sync switch and independent choices. Explicit sign-out forgets the location’s choices. Other locations keep theirs.

## Space before automatic downloads

[KeptFolders](../mac/Sources/App/KeptFolders.swift) charges the server’s byte total for each folder, less the sizes of the files that are already on this Mac. A hundred files can consist of 99 tiny entries and one 100 GB movie. A count alone cannot show how many bytes remain. The progress count skips excluded subtrees, separate pins and duplicate IDs.

A file whose size the system doesn’t give counts as missing. For a folder already accepted, nothing more is reserved once the reported file count is present. The app combines pending totals across its accounts before accepting new folders. The reserve remains the larger of 10% of disk capacity and 20 GB.

This check governs automatic acceptance. Finder commands explicitly request a download. The app cannot reserve disk blocks against other programs, stop future growth in a folder, or verify versions from the materialized file count. Recheck available space before large offline jobs.

## Replay after an interruption

[ChangeEnumerator](../mac/Sources/Files/Enumerators.swift) accepts existing server-only anchors. When local policies need delivery it adds a receipt to the outgoing anchor and requests another page. The extension keeps the offered IDs pending until File Provider sends back that receipt. Only the server cursor goes to the server. A retry with an older anchor reoffers pending IDs. A stale receipt cannot acknowledge a newer offer.

## Verification

Run `make test-app` for the [Mac regression tests](../mac/Tests/KeepingTests.swift). They cover legacy preferences, opposite choices on one shared ID, session expiry versus sign-out, interrupted delivery and stale acknowledgements, a large missing file, cached exceptions and two accounts competing for space. Run `make test-live` for the driver and server round trip.

For a Finder check, pin the same shared folder in one of two accounts and exclude it in the other. Add a large file remotely, allow downloads to finish, disconnect and open the file from the first location. Check the second location independently. Repeat after terminating the extension during a local policy update. These checks require a real File Provider domain and are separate from the automated tests.
