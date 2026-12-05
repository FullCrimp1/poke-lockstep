#!/usr/bin/env bash
# Wider differential search: runs battles_vs_showdown at seed offsets FROM, FROM+STEP, ... below
# TO (BATTLE_SEED_OFFSET), JOBS at a time (default 3: each offset already runs six Showdown processes, so
# more jobs only queue on the CPU), and lists each offset as ok or FAIL.
#
#     scripts/sweep.sh FROM TO STEP [JOBS]        e.g. scripts/sweep.sh 0 25000 150
#
# Logs go to out/sweep/<offset>.log; the summary to out/sweep/summary.txt (sorted by offset); with
# ENGINE set, to out/sweep-<engine>/.
# Builds once with the `fast` profile, then runs the test binary directly, so editing the source
# while it runs does not change what is tested. Battles whose engine states match the digest of
# Showdown's earlier run skip Showdown (oracle::run_batch_unless_matched), so a repeat sweep only
# reruns what changed; ORACLE_CACHE=off reruns everything.
# The exit status is 1 if any offset failed.
# ENGINE=engine-all runs the all-formats engine instead of crates/engine.
set -euo pipefail
cd "$(dirname "$0")/.."
engine=${ENGINE:-engine}
if [ $# -lt 3 ]; then
    sed -n '2,8p' "$0"
    exit 2
fi
from=$1 to=$2 step=$3 jobs=${4:-3}
bin=$(cargo test -q --profile fast --manifest-path "crates/$engine/Cargo.toml" --test battles_vs_showdown --no-run \
    --message-format=json | python3 -c '
import json, sys
for line in sys.stdin:
    exe = json.loads(line).get("executable")
    if exe:
        print(exe)
')
out=out/sweep${ENGINE:+-$ENGINE}
rm -rf "$out"
mkdir -p "$out"
seq "$from" "$step" $((to - 1)) | xargs -P "$jobs" -I{} sh -c \
    'if BATTLE_SEED_OFFSET={} "$1" > "$2/{}.log" 2>&1; then echo "{} ok"; else echo "{} FAIL"; fi' \
    _ "$bin" "$out" | sort -n > "$out/summary.txt"
failed=$(grep FAIL "$out/summary.txt" | cut -d' ' -f1 | tr '\n' ' ' || true)
echo "$(grep -c ' ok' "$out/summary.txt" || true) ok, $(grep -c FAIL "$out/summary.txt" || true) failed:" "$failed"
# Exit 1 when any offset failed.
[ -z "$failed" ]
