# Upload and restore checks

## Multipart uploads

The first accepted payload for an upload part wins. Identical retries succeed without a rewrite. A different payload at the same index gets HTTP 409. Independent parts may still arrive in parallel. A bounded set of locks serializes overlapping retries, and the blocking writer retains its locks even if the HTTP request times out.

The server flushes each part before recording it in SQLite. It then reads the part back and compares it with what was sent. A part that differs isn’t recorded, and the client sends it again. The server remembers in memory which parts it has read back. Before marking an upload complete, it checks the object length and reads the parts it doesn’t remember, which are those from before a restart. Each part it has read stays remembered, so a client that stops waiting after a minute and asks again finds the check further along. If a restart interrupted completion after the rename, it verifies the file at the final path. A bad staged part loses its receipt, and the answer is `part_damaged`. A client can list the upload and resend the missing part. The Mac sends the whole file again, up to twice, before it reports an error. A damaged part in an already renamed object requires a new upload.

This costs a flush and a read on the NAS for each part. The operating system may answer the read from its cache. Damage to a part after that, while the server keeps running, is found only when the file is read or by `verify`. Every read has its own timeout. Small single-request uploads follow their existing path. A NAS must honor flush and rename requests for power-loss durability. The tests simulate damage and interruption on local storage. They do not establish power-loss behavior or throughput on an actual NAS.

## Folder history

Restoring an item renamed within a folder follows the same rule as restoring a moved item. The current name and newer contents stay intact. The old contents return at the historical name, using a numbered name when necessary. A repeated restore can reuse the numbered copy. A case-only rename of a folder also needs a distinct name on a case-insensitive volume.

A copied file or package uses the ordinary new-file quota check. This counts the data, resource fork, package manifest and distinct package parts as applicable. A quota failure rolls back the restore transaction.

## Regression tests

Run from the repository root. The HTTP tests start temporary loopback listeners.

```sh
cargo test --manifest-path server/Cargo.toml --test server -- part
cargo test --manifest-path server/Cargo.toml --lib model::history
```

- `overlapping_part_retries_cannot_replace_the_receipted_bytes` races two different payloads and repeats the winning one twice in parallel.
- `a_check_goes_on_where_an_earlier_try_ended` reads each part back when it comes, and after a restart never reads the same part twice.
- `multipart_verification_rejects_damaged_or_mismatched_middle_parts` damages a middle block without shortening the file, substitutes a readable block with a different hash, repairs both failures and resumes after a simulated interruption following the rename.
- `renamed_items_are_copied_back_without_reverting_the_new_name` restores renamed files and folders twice, including a file edited after its rename.
- `a_case_only_rename_keeps_both_folders` protects later edits inside the renamed folder.
- `restored_copies_count_resource_forks_towards_the_limit` checks that a one-byte file with a 500-byte fork cannot be copied twice into a 1,000-byte space.
