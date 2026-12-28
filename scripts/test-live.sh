#!/bin/bash
# Runs the File Provider driver's own code against a development server, the
# way the system would call it but without a place in Finder. A second server
# beside it shows that the app keeps the two apart, and leaves it to each Mac
# what to keep downloaded. It also has a cache for the office. Each has the port after its
# own as well, for its stand-in for Pocket ID.
set -euo pipefail
cd "$(dirname "$0")/.."
first=${FILGRUVAN_PORT:-8443}
second=${FILGRUVAN_SECOND_PORT:-$((first + 10))}
started=()
trap '[ ${#started[@]} = 0 ] || kill "${started[@]}"' EXIT
serve() { # port, folder, what is different about it
    curl -fs "http://localhost:$1/healthz" >/dev/null && return
    (cd server && cargo build --quiet --example dev)
    server/target/debug/examples/dev "$2" "$1" ${3:-} >/dev/null 2>&1 &
    started+=($!)
    for _ in $(seq 50); do curl -fs "http://localhost:$1/healthz" >/dev/null && return; sleep 0.1; done
    echo "No server on port $1" >&2
    return 1
}
serve "$first" target/dev
serve "$second" target/dev-second "apart cache"
export TEST_RUNNER_FILGRUVAN_ACCOUNT TEST_RUNNER_FILGRUVAN_SECOND TEST_RUNNER_FILGRUVAN_AGAIN TEST_RUNNER_FILGRUVAN_OTHER TEST_RUNNER_FILGRUVAN_QUIET
TEST_RUNNER_FILGRUVAN_ACCOUNT=$(scripts/sign-in.py "ann berg" "http://localhost:$first")
TEST_RUNNER_FILGRUVAN_SECOND=$(scripts/sign-in.py "ann berg" "http://localhost:$second")
TEST_RUNNER_FILGRUVAN_AGAIN=$(scripts/sign-in.py "ann berg" "http://localhost:$second")
TEST_RUNNER_FILGRUVAN_OTHER=$(scripts/sign-in.py "bob lind" "http://localhost:$second")
TEST_RUNNER_FILGRUVAN_QUIET=$(scripts/sign-in.py "cleo dahl" "http://localhost:$first")
suites=(LiveTests LiveThumbnailsTests LiveTextsTests HistoryTests TwoServersTests SharingTests KeepingLiveTests TimelineTests NearbyTests ListeningTests)
result=$(xcodebuild ${XCODEBUILD_FLAGS:--project mac/Filgruvan.xcodeproj} -scheme Filgruvan test "${suites[@]/#/-only-testing:Tests/}" 2>&1) || failed=1
grep -E "error:|✘|recorded an issue|Test run|^\*\*" <<<"$result" || true
# Skipped tests would also count as a success to xcodebuild.
for suite in "${suites[@]}"; do grep -q "Suite $suite passed" <<<"$result" || failed=1; done
[ -z "${failed:-}" ]
