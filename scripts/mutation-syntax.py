#!/usr/bin/env python3
"""Mutation specs whose mutant is not valid Rust syntax: each placed spec's "new" is put in its file
and the result parsed by rustfmt, in seconds a spec (no build). A syntax error has no error code,
and mutate.py once read such a mutant's failed build as a crash, i.e. caught.

    python3 scripts/mutation-syntax.py [SPEC.json ...]

With no specs: every crates/*/mutations/*.json. Unplaced and retired specs are skipped
(scripts/mutation-placement.py lists the unplaced). Type errors are not found here: mutate.py
reports those as "does not compile". Exit status 1 when any mutant does not parse.
"""
import importlib.util
import json
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("mutate", ROOT / "scripts" / "mutate.py")
mutate = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(mutate)


def parses(text: str, scratch: Path) -> bool:
    scratch.write_text(text)
    result = subprocess.run(
        ["rustfmt", "--edition", "2024", "--check", str(scratch)],
        capture_output=True,
        text=True,
    )
    # rustfmt's own complaints (error[internal]: trailing whitespace, over-long lines) are not
    # syntax errors; anything else on stderr is.
    errors = [line for line in result.stderr.splitlines()
              if "error" in line and "error[internal]" not in line
              and "failed to format" not in line]
    return not errors


def main() -> None:
    specs = [Path(a) for a in sys.argv[1:]] or sorted(ROOT.glob("crates/*/mutations/*.json"))
    sources = {p: p.read_text() for p in (ROOT / "crates").rglob("*.rs") if "target" not in p.parts}
    bad = []
    checked = 0
    with tempfile.TemporaryDirectory() as tmp:
        scratch = Path(tmp) / "mutant.rs"
        for spec in specs:
            crate = mutate.spec_crate(str(spec))
            for m in json.loads(spec.read_text()):
                if "retired" in m:
                    continue
                path = mutate.locate(m, crate, sources)
                if path is None:
                    continue
                checked += 1
                if not parses(sources[path].replace(m["old"], m["new"]), scratch):
                    bad.append(f"{spec.relative_to(ROOT)}: {m['name']}")
    for line in bad:
        print(f"does not parse: {line}")
    print(f"{checked} mutants parsed, {len(bad)} with a syntax error")
    if bad:
        print("FAILED: fix their \"new\" text (mutate.py would report them as not compiling)")
        sys.exit(1)


if __name__ == "__main__":
    main()
