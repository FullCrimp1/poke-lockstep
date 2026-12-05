#!/usr/bin/env bash
# engine-all's gate in chunks (after a Showdown pin move): runs scripts/sweep-all.sh for each
# "format chance from to" line of LIST in turn (150 battles per offset, 2 jobs: the machine is
# shared), each under `timeout 1500`, and tallies each format's offset logs: a log without "test
# result: ok" is a failure (differ, panic, unread offset, too few battles finished). The tally and
# a copy of the logs go to out/sweep-chunks/NAME/. Run the whole chunk under `timeout 1800`.
#
#     timeout 1800 scripts/sweep-chunk.sh c06 out/sweep-chunks/c06.txt
set -u
cd "$(dirname "$0")/.."
name=$1 list=$2
res=out/sweep-chunks/$name
mkdir -p "$res"
: > "$res/tally.txt"
start=$(date +%s)
while read -r format chance from to; do
    [ -z "$format" ] && continue
    t0=$(date +%s)
    CHANCE=$chance timeout 1500 scripts/sweep-all.sh "$format" "$from" "$to" 150 2 > "$res/$format-$chance.out" 2>&1
    dir=out/sweep-all/$format-$chance
    total=$(ls "$dir"/*.log 2>/dev/null | wc -l)
    expected=$(( (to - from + 149) / 150 ))
    bad=$(grep -L "test result: ok" "$dir"/*.log 2>/dev/null | xargs -r -n1 basename | sed 's/.log//' | sort -n | tr '\n' ' ')
    nbad=$(grep -L "test result: ok" "$dir"/*.log 2>/dev/null | wc -l)
    echo "$format $chance $from-$to: $((total - nbad)) of $expected ok, logs $total, failing: ${bad:-none} ($(( $(date +%s) - t0 )) s)" | tee -a "$res/tally.txt"
    mkdir -p "$res/logs/$format-$chance"; cp "$dir"/*.log "$res/logs/$format-$chance/" 2>/dev/null
done < "$list"
echo "chunk $name done in $(( $(date +%s) - start )) s" | tee -a "$res/tally.txt"
