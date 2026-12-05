#!/usr/bin/env bash
# Lines up the engine's random draws with Showdown's for one seeded comparison battle.
#
#   scripts/rng-diff.sh <format> <battle index> [first step] [last step]
#
# The battle is one from tests/battles_vs_showdown.rs, saved with its SAVE_JOB hook. With
# ENGINE=engine-all, any in-scope format: a battle of chosen_format_matches_showdown (prefix
# BATTLE_SEED_OFFSET and CHANCE as the sweep-all.sh run that found it).
# ENGINE=engine-all runs the all-formats engine instead of crates/engine.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/regulation.sh   # REG_FORMAT and the other ids (data/regulation.json)
engine=${ENGINE:-engine}
# The Node tools below load the engine's own Showdown pin (tools/showdown-root.js).
[ "$engine" = engine-all ] && export SHOWDOWN_PIN=all

format=$1 index=$2 first=${3:-0} last=${4:-100000}
ignored=()
case $format in
  "$REG_FORMAT") test=doubles_seeded_matches_showdown ;;
  "$REG_BSS_FORMAT") test=singles_seeded_matches_showdown ;;
  *)
    if [ "$engine" != engine-all ]; then echo "unknown format $format" >&2; exit 1; fi
    test=chosen_format_matches_showdown ignored=(--ignored)
    export FORMAT=$format ;;
esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

SAVE_JOB="$format:$index:$work/job.json" \
  cargo test -q --manifest-path "crates/$engine/Cargo.toml" --test battles_vs_showdown "$test" -- "${ignored[@]}" >/dev/null 2>&1 || true
cargo run -q --manifest-path "crates/$engine/Cargo.toml" --example replay --features trace-rng -- "$work/job.json" \
  2>"$work/engine.txt" >/dev/null || true
node tools/showdown-driver/rng-compare.js "$work/job.json" "$work/engine.txt" "$first" "$last"
