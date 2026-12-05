#!/usr/bin/env bash
# Build, lint and test everything (the comparison tests need the Showdown builds:
# scripts/setup-showdown.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -q -- -D warnings
cargo test --workspace -q
node --test tools/*.test.js tools/showdown-driver/*.test.js tools/datagen/*.test.js > /dev/null
# Not a failure: mutation specs whose "old" text no longer places (mutate.py would skip them).
if ! unplaced=$(python3 scripts/mutation-placement.py --quiet); then
    echo "warning: $unplaced mutation spec(s) no longer place (python3 scripts/mutation-placement.py)" >&2
fi
