#!/usr/bin/env python3
"""Mutation specs whose "old" text no longer occurs exactly once in their crate (so mutate.py
skips them and they guard nothing). Uses mutate.py's own placement rule (`locate`).

    python3 scripts/mutation-placement.py [SPEC.json ...] [--quiet] [--json]

With no specs: every crates/*/mutations/*.json. Prints each unplaced mutation (spec, name, and
whether "old" is missing or occurs more than once); --quiet prints only the count; --json the
list as JSON. Retired specs (with "retired": why, in mutations/retired.json) are left out. Exit status 1 when any is unplaced (a gate's failure; check.sh only warns).
"""
import importlib.util
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("mutate", ROOT / "scripts" / "mutate.py")
mutate = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mutate)


def unplaced(specs: list[Path]) -> list[dict]:
    sources = {p: p.read_text() for p in (ROOT / "crates").rglob("*.rs") if "target" not in p.parts}
    out = []
    for spec in specs:
        crate = mutate.spec_crate(str(spec))
        for m in json.loads(spec.read_text()):
            if "retired" in m or mutate.locate(m, crate, sources) is not None:
                continue
            count = sum(t.count(m["old"]) for p, t in sources.items() if p.is_relative_to(crate))
            out.append({"spec": str(spec.relative_to(ROOT)), "name": m["name"],
                        "why": "missing" if count == 0 else f"{count} places",
                        "noted": "note" in m})
    return out


def main() -> None:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    specs = [Path(a).resolve() for a in args] or sorted((ROOT / "crates").glob("*/mutations/*.json"))
    bad = unplaced(specs)
    if "--json" in sys.argv:
        print(json.dumps(bad, indent=1))
    elif "--quiet" in sys.argv:
        print(len(bad))
    else:
        for b in bad:
            print(f"{b['spec']}: {b['name']}: 'old' {b['why']}" + (" (noted)" if b["noted"] else ""))
        print(f"{len(bad)} unplaced mutation spec(s)")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
