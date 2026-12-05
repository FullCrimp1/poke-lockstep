#!/usr/bin/env bash
# engine-all's differential sweep in any in-scope format (data/all/formats.json): runs
# battles_vs_showdown's chosen_format_matches_showdown (150 battles per offset) at seed offsets
# FROM, FROM+STEP, ... below TO, JOBS at a time, in chance mode CHANCE (seeded by default; min, max).
#
#     scripts/sweep-all.sh FORMAT FROM TO STEP [JOBS]      e.g. scripts/sweep-all.sh gen9randombattle 0 3000 150
#
# Random formats take their teams from Showdown's own generator. Logs go to
# out/sweep-all/<format>-<chance>/<offset>.log, the summary to summary.txt beside them (sorted by
# offset); the exit status is 1 if any offset failed. Builds once with the `fast` profile and runs
# the test binary directly, as scripts/sweep.sh does.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ $# -lt 4 ]; then
    sed -n '2,6p' "$0"
    exit 2
fi
format=$1 from=$2 to=$3 step=$4 jobs=${5:-3} chance=${CHANCE:-seeded}
bin=$(cargo test -q --profile fast --manifest-path crates/engine-all/Cargo.toml --test battles_vs_showdown --no-run \
    --message-format=json | python3 -c '
import json, sys
for line in sys.stdin:
    exe = json.loads(line).get("executable")
    if exe:
        print(exe)
')
out=out/sweep-all/$format-$chance
rm -rf "$out"
mkdir -p "$out"
seq "$from" "$step" $((to - 1)) | FORMAT=$format CHANCE=$chance xargs -P "$jobs" -I{} sh -c \
    'if BATTLE_SEED_OFFSET={} "$1" --ignored chosen_format > "$2/{}.log" 2>&1; then echo "{} ok"; else echo "{} FAIL"; fi' \
    _ "$bin" "$out" | sort -n > "$out/summary.txt"
ok=$(grep -c ' ok' "$out/summary.txt" || true)
failed=$(grep -c FAIL "$out/summary.txt" || true)
echo "$format $chance: $ok ok, $failed failed: $(grep FAIL "$out/summary.txt" | cut -d' ' -f1 | tr '\n' ' ')"
[ "$failed" -eq 0 ]
