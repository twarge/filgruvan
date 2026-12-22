#!/bin/bash
# Runs the File Provider driver's own code against a development server, the
# way the system would call it but without a place in Finder.
set -euo pipefail
cd "$(dirname "$0")/.."
if ! curl -fs http://localhost:8443/healthz >/dev/null; then
    (cd server && cargo build --quiet --example dev)
    server/target/debug/examples/dev >/dev/null 2>&1 &
    trap "kill $!" EXIT
    for _ in $(seq 50); do curl -fs http://localhost:8443/healthz >/dev/null && break; sleep 0.1; done
fi
export TEST_RUNNER_FILGRUVAN_ACCOUNT
TEST_RUNNER_FILGRUVAN_ACCOUNT=$(scripts/sign-in.py "ann berg")
result=$(xcodebuild -project mac/Filgruvan.xcodeproj -scheme Filgruvan test -only-testing:Tests/LiveTests -only-testing:Tests/HistoryTests 2>&1) || failed=1
grep -E "error:|✘|Test run|^\*\*" <<<"$result" || true
# Skipped tests would also count as a success to xcodebuild.
grep -q "Suite LiveTests passed" <<<"$result" && grep -q "Suite HistoryTests passed" <<<"$result" && [ -z "${failed:-}" ]
