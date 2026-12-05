"""The regulation sleek plays, read from data/regulation.json: the one place it is set (to
switch regulations, change it there and rebuild). The engine reads the same file at build time
(crates/engine/build.rs: engine::FORMAT); scripts/regulation.sh and tools/regulation.js derive the
same ids from it.

    import regulation            # from a script in scripts/ (its folder is on sys.path)
    regulation.FORMAT            # 'gen9championsvgc2026regmd'
    regulation.BSS_FORMAT        # 'gen9championsbssregmd'
    regulation.POOL              # absolute path of data/<FORMAT>.json
    regulation.load_pool()       # that file, parsed
"""
import json
import os
import re

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
FILE = os.path.join(ROOT, "crates", "engine", "data", "regulation.json")
with open(FILE) as f:
    _raw = json.load(f)
for _key in ("regulation", "vgc_prefix", "bss_prefix"):
    if not isinstance(_raw.get(_key), str) or not re.fullmatch(r"[a-z0-9]+", _raw[_key]):
        raise ValueError(f'{FILE}: "{_key}" must be a Showdown id (lower-case letters and digits)')

REGULATION = _raw["regulation"]
FORMAT = _raw["vgc_prefix"] + REGULATION
BSS_FORMAT = _raw["bss_prefix"] + REGULATION
BO3_FORMAT = FORMAT + "bo3"
OTS_FORMAT = FORMAT + "ots"
OTS_RANDOM_FORMAT = FORMAT + "otsrandom"
POOL = os.path.join(ROOT, "crates", "engine", "data", FORMAT + ".json")
LEARNSETS = os.path.join(ROOT, "crates", "engine", "data", FORMAT + ".learnsets.json")


def load_pool():
    """The exported pool (species, moves, abilities, items, ...)."""
    with open(POOL) as f:
        return json.load(f)


if __name__ == "__main__":
    for name in ("REGULATION", "FORMAT", "BSS_FORMAT", "BO3_FORMAT", "OTS_FORMAT",
                 "OTS_RANDOM_FORMAT", "POOL", "LEARNSETS"):
        print(f"{name}={globals()[name]}")
