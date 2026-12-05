#!/usr/bin/env bash
# Fetches and builds the pinned Showdowns used as the correctness oracle (git submodules):
# vendor/pokemon-showdown (sleek) and, when engine-all's pin is another commit,
# vendor/showdown-all (engine-all). While the two pins are the same commit, engine-all uses
# sleek's build and vendor/showdown-all stays empty.
#
#     scripts/setup-showdown.sh          # both pins as recorded
#     scripts/setup-showdown.sh sleek    # only vendor/pokemon-showdown
#     scripts/setup-showdown.sh all      # only vendor/showdown-all (even at sleek's commit)
set -euo pipefail
cd "$(dirname "$0")/.."
build() {
    git submodule update --init --depth 1 "$1"
    (cd "$1" && npm ci --no-audit --no-fund && node build)
}
case ${1:-both} in
sleek) build vendor/pokemon-showdown ;;
all) build vendor/showdown-all ;;
both)
    build vendor/pokemon-showdown
    if [ "$(git rev-parse :vendor/showdown-all)" != "$(git rev-parse :vendor/pokemon-showdown)" ]; then
        build vendor/showdown-all
    fi
    ;;
*) sed -n '2,9p' "$0"; exit 2 ;;
esac
