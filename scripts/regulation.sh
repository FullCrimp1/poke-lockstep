# The regulation sleek plays, read from data/regulation.json: the one place it is set (to switch
# regulations, change it there and rebuild). Source it from a script:
#
#   . "$(git rev-parse --show-toplevel)/scripts/regulation.sh"     # or a path relative to $0
#
# Sets REG_REGULATION (regmd), REG_FORMAT (gen9championsvgc2026regmd), REG_BSS_FORMAT
# (gen9championsbssregmd), REG_BO3_FORMAT, REG_OTS_FORMAT, REG_OTS_RANDOM_FORMAT (Showdown's
# ladder formats) and REG_POOL (data/<REG_FORMAT>.json, relative to the repository root). The engine
# (crates/engine/build.rs), scripts/regulation.py and tools/regulation.js derive the same ids.
# No jq or python: a field is the string after its key.
_reg_file="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/crates/engine/data/regulation.json"
_reg_field() {
	local value
	value=$(sed -n "s/.*\"$1\"[[:space:]]*:[[:space:]]*\"\([a-z0-9]*\)\".*/\1/p" "$_reg_file")
	[ -n "$value" ] || { echo "$_reg_file: no \"$1\" field (a Showdown id)" >&2; return 1; }
	printf '%s' "$value"
}
REG_REGULATION=$(_reg_field regulation)
REG_FORMAT=$(_reg_field vgc_prefix)$REG_REGULATION
REG_BSS_FORMAT=$(_reg_field bss_prefix)$REG_REGULATION
REG_BO3_FORMAT=${REG_FORMAT}bo3
REG_OTS_FORMAT=${REG_FORMAT}ots
REG_OTS_RANDOM_FORMAT=${REG_FORMAT}otsrandom
REG_POOL=crates/engine/data/$REG_FORMAT.json
unset -f _reg_field
unset _reg_file
