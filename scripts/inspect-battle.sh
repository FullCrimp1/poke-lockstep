#!/usr/bin/env bash
# Saves one comparison battle from tests/battles_vs_showdown.rs and shows its teams and Showdown's
# log, for a first look at a divergence a test or a sweep reported.
#
#   scripts/inspect-battle.sh <offset> <doubles|singles|format id> <min|max|seeded> <battle index> [first step] [last step]
#
# <offset> is the sweep's BATTLE_SEED_OFFSET (0 for the plain test run). The job is kept in
# out/inspect/, for `node tools/showdown-driver/inspect.js` (state, trace) and the engine's
# `replay` example.
# ENGINE=engine-all runs the all-formats engine instead of crates/engine.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/regulation.sh   # REG_FORMAT and the other ids (data/regulation.json)
engine=${ENGINE:-engine}
# The Node tools below load the engine's own Showdown pin (tools/showdown-root.js).
[ "$engine" = engine-all ] && export SHOWDOWN_PIN=all

offset=$1 kind=$2 mode=$3 index=$4 first=${5:-1} last=${6:-100000}
# A format id (ENGINE=engine-all) picks a battle of chosen_format_matches_showdown, as sweep-all.sh runs it.
test="${kind}_${mode}" ignored=()
case $kind in
  doubles) format=$REG_FORMAT ;;
  singles) format=$REG_BSS_FORMAT ;;
  *)
    if [ "$engine" != engine-all ]; then echo "kind must be doubles or singles" >&2; exit 1; fi
    format=$kind test=chosen_format_matches_showdown ignored=(--ignored)
    export FORMAT=$format CHANCE=$mode ;;
esac
mkdir -p out/inspect
job="out/inspect/${offset}_${kind}_${mode}_${index}.json"
SAVE_JOB="$format:$index:$PWD/$job" BATTLE_SEED_OFFSET=$offset \
  cargo test -q --profile fast --manifest-path "crates/$engine/Cargo.toml" --test battles_vs_showdown -- "$test" "${ignored[@]}" >/dev/null 2>&1 || true
python3 - "$job" <<'EOF'
import json, sys
job = json.load(open(sys.argv[1]))
for player, team in zip(('p1', 'p2'), job['setup']['teams']):
    for mon in team:
        print(player, mon['species'], '|', mon['ability'], '|', mon.get('item'), '|', ', '.join(mon['moves']))
EOF
node tools/showdown-driver/inspect.js log "$job" "$first" "$last"
echo "job: $job"
